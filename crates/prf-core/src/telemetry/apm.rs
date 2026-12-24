//! Elastic APM over OTLP/HTTP (`POST <server>/v1/traces`, bearer secret token): APM Server maps a
//! `server` span to a transaction and its `exception` events to errors.

use crate::config::ApmConfig;
use axum::http::HeaderMap;
use opentelemetry::KeyValue;
use opentelemetry::propagation::{Extractor, TextMapPropagator};
use opentelemetry::trace::TracerProvider as _;
use opentelemetry_otlp::{WithExportConfig, WithHttpConfig};
use opentelemetry_sdk::propagation::TraceContextPropagator;
use opentelemetry_sdk::trace::{SdkTracerProvider, SpanData, SpanExporter, Tracer};
use opentelemetry_sdk::{Resource, error::OTelSdkResult};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tracing_opentelemetry::{OpenTelemetryLayer, OpenTelemetrySpanExt};

const EXPORT_TIMEOUT: Duration = Duration::from_secs(10);
const FAILURE_REPORT_INTERVAL: Duration = Duration::from_secs(60);

pub(super) fn provider(server_url: &str, config: &ApmConfig) -> anyhow::Result<SdkTracerProvider> {
    let headers = config.secret_token.iter().map(|t| ("Authorization".to_string(), format!("Bearer {}", t.expose())));
    // Built off the async runtime: a blocking client must not be created or dropped on it.
    let client = std::thread::spawn(|| reqwest::blocking::Client::builder().timeout(EXPORT_TIMEOUT).build())
        .join()
        .map_err(|_| anyhow::anyhow!("APM: building the HTTP client panicked"))??;
    let exporter = opentelemetry_otlp::SpanExporter::builder()
        .with_http()
        .with_http_client(client)
        .with_endpoint(format!("{}/v1/traces", server_url.trim_end_matches('/')))
        .with_headers(headers.collect())
        .with_timeout(EXPORT_TIMEOUT)
        .build()?;
    let environment = config.environment.clone();
    let resource = Resource::builder()
        .with_service_name(config.service_name.clone())
        .with_attributes([
            KeyValue::new("deployment.environment", environment.clone()),
            KeyValue::new("deployment.environment.name", environment),
        ])
        .build();
    let exporter = Reporting { inner: exporter, server: server_url.to_string(), last_report: Mutex::new(None) };
    Ok(SdkTracerProvider::builder().with_batch_exporter(exporter).with_resource(resource).build())
}

/// The OTLP exporter, saying on stderr (at most once a minute) when APM Server cannot be
/// reached or refuses the token: the SDK itself drops failed batches silently.
#[derive(Debug)]
struct Reporting<E> {
    inner: E,
    server: String,
    last_report: Mutex<Option<Instant>>,
}

impl<E: SpanExporter> SpanExporter for Reporting<E> {
    async fn export(&self, batch: Vec<SpanData>) -> OTelSdkResult {
        let result = self.inner.export(batch).await;
        if let Err(e) = &result {
            let now = Instant::now();
            let mut last = self.last_report.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if last.is_none_or(|t| now.duration_since(t) >= FAILURE_REPORT_INTERVAL) {
                *last = Some(now);
                eprintln!("WARNING: APM ({}) export failed: {e}; dropping traces, next report in 60s", self.server);
            }
        }
        result
    }

    fn shutdown_with_timeout(&self, timeout: Duration) -> OTelSdkResult {
        self.inner.shutdown_with_timeout(timeout)
    }

    fn force_flush(&self) -> OTelSdkResult {
        self.inner.force_flush()
    }

    fn set_resource(&mut self, resource: &Resource) {
        self.inner.set_resource(resource);
    }
}

pub(super) fn layer<S>(provider: &SdkTracerProvider) -> OpenTelemetryLayer<S, Tracer>
where
    S: tracing::Subscriber + for<'span> tracing_subscriber::registry::LookupSpan<'span>,
{
    let layer = tracing_opentelemetry::layer().with_tracer(provider.tracer("prf-core"));
    layer.with_error_records_to_exceptions(true).with_threads(false)
}

/// Makes `span` a child of the caller's trace when the request carries a W3C `traceparent`.
pub fn continue_trace(span: &tracing::Span, headers: &HeaderMap) {
    if headers.contains_key("traceparent") {
        let _ = span.set_parent(TraceContextPropagator::new().extract(&Headers(headers)));
    }
}

struct Headers<'a>(&'a HeaderMap);

impl Extractor for Headers<'_> {
    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(|v| v.to_str().ok())
    }

    fn keys(&self) -> Vec<&str> {
        self.0.keys().map(axum::http::HeaderName::as_str).collect()
    }
}
