//! Logging, tracing and shipping them out of the process.
//!
//! Three `tracing` layers, each with its own filter, so turning one up never floods another:
//!
//! - **stdout**: text (local) or one JSON object per line. `RUST_LOG` (full `EnvFilter` syntax)
//!   wins; otherwise `LOG_LEVEL` applies to everything, with the chatty HTTP internals at `warn`.
//! - **Elastic APM** ([`ApmConfig`]): spans at `info` and above go to APM Server over OTLP/HTTP
//!   (APM Server speaks OTLP natively, no APM agent needed). The `request` span the access-log
//!   middleware opens becomes one transaction per request, named `METHOD /route/{param}`;
//!   `error` events inside it become its errors. A `traceparent` header from the caller
//!   continues the caller's trace.
//! - **Log center** ([`LogCenterConfig`]): events at `ELK_LOG_LEVEL` and above (default `ERROR`,
//!   so nothing in normal operation) are indexed into `<ELK_LOG_INDEX_PREFIX>-YYYY.MM.DD`.
//!
//! Neither exporter can fail or slow a request: both queue in memory, drop when the queue is
//! full, and send from their own thread. An unreachable APM server or log node costs data, not
//! latency, and is reported on stderr (never through `tracing`, which would loop).
//!
//! Keep the [`Telemetry`] that [`init`] returns until the server has stopped, then call
//! [`Telemetry::shutdown`] (or drop it) to flush what is still queued.

mod apm;
mod log_center;

pub use apm::continue_trace;
pub use log_center::LogCenterLayer;

use crate::config::{ApmConfig, LogCenterConfig, LogConfig};
use std::sync::atomic::{AtomicBool, Ordering};
use tracing_subscriber::filter::{FilterExt, LevelFilter, Targets, filter_fn};
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;
use tracing_subscriber::{EnvFilter, Layer};

/// Targets that never reach APM or the log center: the exporters' own HTTP stack, whose
/// records about a failed export would otherwise be exported in turn.
const EXPORTER_TARGETS: [&str; 7] = ["hyper", "hyper_util", "h2", "reqwest", "rustls", "opentelemetry", "tower"];

static APM_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Is a span exporter installed? The access-log middleware adds the APM attributes only then.
pub fn apm_active() -> bool {
    APM_ACTIVE.load(Ordering::Relaxed)
}

/// Flushes the exporters on [`shutdown`](Self::shutdown) or drop.
#[must_use = "dropping it flushes and stops APM and the log center"]
pub struct Telemetry {
    apm: Option<opentelemetry_sdk::trace::SdkTracerProvider>,
    log_center: Option<log_center::Handle>,
}

impl Telemetry {
    /// Is APM exporting?
    pub fn apm_enabled(&self) -> bool {
        self.apm.is_some()
    }

    /// Is the log center shipping?
    pub fn log_center_enabled(&self) -> bool {
        self.log_center.is_some()
    }

    /// Sends what is queued (a few seconds at most), then stops both exporters.
    pub fn shutdown(mut self) {
        self.flush_and_stop();
    }

    fn flush_and_stop(&mut self) {
        if let Some(provider) = self.apm.take() {
            APM_ACTIVE.store(false, Ordering::Relaxed);
            if let Err(e) = provider.shutdown() {
                eprintln!("WARNING: APM shutdown: {e}");
            }
        }
        if let Some(log_center) = self.log_center.take() {
            log_center.flush(std::time::Duration::from_secs(5));
        }
    }
}

impl Drop for Telemetry {
    fn drop(&mut self) {
        self.flush_and_stop();
    }
}

/// Installs the global subscriber: stdout, plus APM and the log center when configured.
pub fn init(config: &LogConfig) -> anyhow::Result<Telemetry> {
    let stdout_filter = EnvFilter::try_from_default_env().or_else(|_| {
        EnvFilter::try_new(format!("{},hyper=warn,h2=warn,tower=warn,reqwest=warn", config.level.to_lowercase()))
    })?;
    let stdout = if config.format.eq_ignore_ascii_case("json") {
        tracing_subscriber::fmt::layer()
            .json()
            .with_current_span(true)
            .with_span_list(false)
            .with_file(true)
            .with_line_number(true)
            .with_filter(stdout_filter)
            .boxed()
    } else {
        tracing_subscriber::fmt::layer().with_file(true).with_line_number(true).with_filter(stdout_filter).boxed()
    };

    let apm = apm_provider(&config.apm)?;
    let apm_layer = apm.as_ref().map(|provider| {
        // `access` lines would add one event per transaction that says what the span already does.
        apm::layer(provider).with_filter(quiet(LevelFilter::INFO).with_target("access", LevelFilter::OFF))
    });

    let node = log_center_node(&config.log_center);
    let (log_center, log_center_layer) = match node {
        Some(node) => {
            let (handle, layer) = log_center::start(node, &config.log_center)?;
            // Spans pass (at info) so a record can carry its request's fields; events only from
            // ELK_LOG_LEVEL up.
            let level = config.log_center.level;
            let filter = quiet(LevelFilter::TRACE)
                .and(filter_fn(move |meta| *meta.level() <= if meta.is_span() { tracing::Level::INFO } else { level }));
            (Some(handle), Some(layer.with_filter(filter)))
        }
        None => (None, None),
    };

    tracing_subscriber::registry()
        .with(stdout)
        .with(apm_layer)
        .with(log_center_layer)
        .try_init()
        .map_err(|e| anyhow::anyhow!("telemetry init: {e}"))?;

    if apm.is_some() {
        APM_ACTIVE.store(true, Ordering::Relaxed);
        tracing::info!(service = %config.apm.service_name, "APM on: traces -> {}", config.apm.server_url.as_deref().unwrap_or_default());
    }
    if let Some(node) = node {
        tracing::info!(
            "log center on: records >= {} -> {node}/{}-YYYY.MM.DD",
            config.log_center.level,
            config.log_center.index_prefix
        );
    }
    Ok(Telemetry { apm, log_center })
}

fn quiet(level: LevelFilter) -> Targets {
    EXPORTER_TARGETS
        .iter()
        .fold(Targets::new().with_default(level), |t, target| t.with_target(*target, LevelFilter::OFF))
}

fn apm_provider(config: &ApmConfig) -> anyhow::Result<Option<opentelemetry_sdk::trace::SdkTracerProvider>> {
    if !config.enabled {
        return Ok(None);
    }
    let Some(url) = &config.server_url else {
        eprintln!("WARNING: ELASTIC_APM_ENABLED is set but ELASTIC_APM_SERVER_URL is empty; APM stays off");
        return Ok(None);
    };
    apm::provider(url, config).map(Some)
}

fn log_center_node(config: &LogCenterConfig) -> Option<&str> {
    if !config.enabled {
        return None;
    }
    if config.node.is_none() {
        eprintln!("WARNING: ENABLE_LOG_CENTER is set but ELK_LOG_NODE is empty; the log center stays off");
    }
    config.node.as_deref()
}
