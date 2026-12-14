use crate::error::AppError;
use axum::extract::{Request, State};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::time::Duration;

/// Answers 504 (JSON error shape) when the inner service takes longer than `limit`; the
/// handler's future is dropped, so its in-flight work is cancelled.
pub async fn timeout(State(limit): State<Duration>, request: Request, next: Next) -> Response {
    let target = request.uri().path().to_string();
    match tokio::time::timeout(limit, next.run(request)).await {
        Ok(response) => response,
        Err(_) => {
            let message = format!("Request timed out (exceeded {:.1}s)", limit.as_secs_f64());
            tracing::warn!("{target}: {message}");
            AppError::Timeout(message).into_response()
        }
    }
}
