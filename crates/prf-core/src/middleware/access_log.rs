use crate::extract::{ClientIp, RequestId};
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::Response;
use std::sync::Arc;
use std::time::Instant;
use tracing::Instrument;

/// Runs the request inside a `request{request_id, method, path}` span (every log line of the
/// handler carries it) and logs `client "METHOD /path?query" status latency` on target
/// `access`, except for the paths in `skip`.
pub async fn access_log(State(skip): State<Arc<[String]>>, request: Request, next: Next) -> Response {
    let start = Instant::now();
    let (parts, body) = request.into_parts();
    let client = ClientIp::from_parts(&parts);
    let RequestId(request_id) = RequestId::from_parts(&parts);
    let method = parts.method.clone();
    let path = parts.uri.path().to_string();
    let target = parts.uri.path_and_query().map_or_else(|| path.clone(), ToString::to_string);
    let span = tracing::info_span!("request", %request_id, %method, %path);
    let response = next.run(Request::from_parts(parts, body)).instrument(span.clone()).await;
    if !skip.contains(&path) {
        let status = response.status().as_u16();
        let latency_ms = start.elapsed().as_secs_f64() * 1000.0;
        span.in_scope(|| {
            tracing::info!(target: "access", status, latency_ms, %client, "{client} \"{method} {target}\" {status} {latency_ms:.1}ms");
        });
    }
    response
}
