use crate::extract::{ClientIp, RequestId};
use axum::extract::{MatchedPath, Request, State};
use axum::middleware::Next;
use axum::response::Response;
use std::sync::Arc;
use std::time::Instant;
use tracing::Instrument;

/// Runs the request inside a `request{request_id, method, path}` span (every log line of the
/// handler carries it) and logs `client "METHOD /path?query" status latency` on target
/// `access`, except for the paths in `skip`.
///
/// The span is also the request's Elastic APM transaction (see [`crate::telemetry`]): named
/// `METHOD /route/{param}`, kind `server`, with the OpenTelemetry HTTP attributes, and an error
/// status on 5xx. Those attributes are added only while APM is on. A caller's `traceparent` header makes it part of the caller's trace.
pub async fn access_log(State(skip): State<Arc<[String]>>, request: Request, next: Next) -> Response {
    let start = Instant::now();
    let (parts, body) = request.into_parts();
    let client = ClientIp::from_parts(&parts);
    let RequestId(request_id) = RequestId::from_parts(&parts);
    let method = parts.method.clone();
    let path = parts.uri.path().to_string();
    let target = parts.uri.path_and_query().map_or_else(|| path.clone(), ToString::to_string);
    let span = if crate::telemetry::apm_active() {
        // The route template keeps APM's transaction list short (`/todos/{id}`, not one per id).
        let route = parts.extensions.get::<MatchedPath>().map(|m| m.as_str().to_string());
        let span = tracing::info_span!(
            "request",
            %request_id,
            %method,
            %path,
            "otel.name" = %format!("{method} {}", route.as_deref().unwrap_or(&path)),
            "otel.kind" = "server",
            "http.request.method" = %method,
            "url.path" = %path,
            "http.route" = route.as_deref(),
            "http.response.status_code" = tracing::field::Empty,
            "otel.status_code" = tracing::field::Empty,
        );
        crate::telemetry::continue_trace(&span, &parts.headers);
        span
    } else {
        tracing::info_span!("request", %request_id, %method, %path)
    };
    let response = next.run(Request::from_parts(parts, body)).instrument(span.clone()).await;
    let status = response.status().as_u16();
    span.record("http.response.status_code", status);
    if response.status().is_server_error() {
        span.record("otel.status_code", "error");
    }
    if !skip.contains(&path) {
        let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
        span.in_scope(|| {
            tracing::info!(target: "access", status, latency_ms, %client, "{client} \"{method} {target}\" {status} {latency_ms:.1}ms");
        });
    }
    response
}
