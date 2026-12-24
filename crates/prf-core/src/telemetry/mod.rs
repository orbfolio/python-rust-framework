//! Three `tracing` layers, each with its own filter: stdout (text or JSON; `RUST_LOG` wins over
//! `LOG_LEVEL`), Elastic APM (one transaction per request, over OTLP/HTTP) and the ELK log
//! center. Exporters queue in memory, drop when full and send from their own thread, so they
//! never slow a request; their failures go to stderr, never through `tracing` (it would loop).

mod apm;
mod log_center;

pub use apm::continue_trace;
pub use log_center::LogCenterLayer;

use crate::config::LogConfig;
use opentelemetry_sdk::trace::SdkTracerProvider;
use std::sync::atomic::{AtomicBool, Ordering};
use tracing_subscriber::filter::{FilterExt, LevelFilter, Targets, filter_fn};
use tracing_subscriber::{EnvFilter, Layer, layer::SubscriberExt, util::SubscriberInitExt};

/// Targets that never reach APM or the log center: the exporters' own HTTP stack, whose
/// records about a failed export would otherwise be exported in turn.
const EXPORTER_TARGETS: [&str; 7] = ["hyper", "hyper_util", "h2", "reqwest", "rustls", "opentelemetry", "tower"];

static APM_ACTIVE: AtomicBool = AtomicBool::new(false);

/// Is a span exporter installed? The access-log middleware adds the APM attributes only then.
pub fn apm_active() -> bool {
    APM_ACTIVE.load(Ordering::Relaxed)
}

/// Keep it until the server has stopped: [`shutdown`](Self::shutdown) or drop flushes the exporters.
#[must_use = "dropping it flushes and stops APM and the log center"]
pub struct Telemetry {
    apm: Option<SdkTracerProvider>,
    log_center: Option<log_center::Handle>,
}

impl Telemetry {
    pub fn apm_enabled(&self) -> bool {
        self.apm.is_some()
    }

    pub fn log_center_enabled(&self) -> bool {
        self.log_center.is_some()
    }

    /// Sends what is queued (a few seconds at most), then stops both exporters, like a drop.
    pub fn shutdown(self) {}
}

impl Drop for Telemetry {
    fn drop(&mut self) {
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

/// Installs the global subscriber: stdout, plus APM and the log center when configured.
pub fn init(config: &LogConfig) -> anyhow::Result<Telemetry> {
    let stdout_filter = EnvFilter::try_from_default_env().or_else(|_| {
        EnvFilter::try_new(format!("{},hyper=warn,h2=warn,tower=warn,reqwest=warn", config.level.to_lowercase()))
    })?;
    let stdout = tracing_subscriber::fmt::layer().with_file(true).with_line_number(true);
    let stdout = if config.format.eq_ignore_ascii_case("json") {
        stdout.json().with_current_span(true).with_span_list(false).with_filter(stdout_filter).boxed()
    } else {
        stdout.with_filter(stdout_filter).boxed()
    };

    let (apm, server_url) = (&config.apm, config.apm.server_url.as_deref());
    if apm.enabled && server_url.is_none() {
        eprintln!("WARNING: ELASTIC_APM_ENABLED is set but ELASTIC_APM_SERVER_URL is empty; APM stays off");
    }
    let apm = server_url.filter(|_| apm.enabled).map(|url| apm::provider(url, apm)).transpose()?;
    // `access` lines would add one event per transaction that says what the span already does.
    let apm_filter = quiet(LevelFilter::INFO).with_target("access", LevelFilter::OFF);
    let apm_layer = apm.as_ref().map(|provider| apm::layer(provider).with_filter(apm_filter));

    let log_center = &config.log_center;
    if log_center.enabled && log_center.node.is_none() {
        eprintln!("WARNING: ENABLE_LOG_CENTER is set but ELK_LOG_NODE is empty; the log center stays off");
    }
    let node = log_center.node.as_deref().filter(|_| log_center.enabled);
    let (handle, log_center_layer) = node.map(|node| log_center::start(node, log_center)).transpose()?.unzip();
    // Spans pass (at info) so a record can carry its request's fields; events only from ELK_LOG_LEVEL up.
    let level = log_center.level;
    let log_center_filter = quiet(LevelFilter::TRACE)
        .and(filter_fn(move |meta| *meta.level() <= if meta.is_span() { tracing::Level::INFO } else { level }));

    tracing_subscriber::registry()
        .with(stdout)
        .with(apm_layer)
        .with(log_center_layer.map(|layer| layer.with_filter(log_center_filter)))
        .try_init()
        .map_err(|e| anyhow::anyhow!("telemetry init: {e}"))?;

    if apm.is_some() {
        APM_ACTIVE.store(true, Ordering::Relaxed);
        tracing::info!(service = %config.apm.service_name, "APM on: traces -> {}", server_url.unwrap_or_default());
    }
    if let Some(node) = node {
        tracing::info!(
            "log center on: records >= {} -> {node}/{}-YYYY.MM.DD",
            log_center.level,
            log_center.index_prefix
        );
    }
    Ok(Telemetry { apm, log_center: handle })
}

fn quiet(level: LevelFilter) -> Targets {
    EXPORTER_TARGETS
        .iter()
        .fold(Targets::new().with_default(level), |t, target| t.with_target(*target, LevelFilter::OFF))
}
