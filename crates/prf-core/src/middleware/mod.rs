//! The standard middleware stack, applied once to the finished router by [`apply`].
//!
//! From the outside in, a request goes through:
//!
//! 1. request id: keeps the caller's `x-request-id`, or sets a UUID, and echoes it back;
//! 2. access log: one line per request, inside a `request` span carrying the id;
//! 3. panic guard: a panicking handler answers a JSON 500, the server keeps running;
//! 4. CORS (`CORS_ORIGINS`), gzip (`COMPRESSION`), body limit (`BODY_LIMIT_BYTES`);
//! 5. timeout (`REQUEST_TIMEOUT_SECONDS`): 504 in the JSON error shape.
//!
//! Unknown routes and methods answer 404 / 405 in the same shape.

mod access_log;
mod timeout;

pub use access_log::access_log;
pub use timeout::timeout;

use crate::config::HttpConfig;
use crate::error::AppError;
use axum::Router;
use axum::extract::DefaultBodyLimit;
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::response::{IntoResponse, Response};
use std::any::Any;
use std::sync::Arc;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowOrigin, Any as AnyOrigin, CorsLayer};
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};

pub const REQUEST_ID_HEADER: &str = "x-request-id";

/// Adds the fallbacks and the whole standard stack to a finished (stateless) router.
pub fn apply(router: Router, config: &HttpConfig) -> Router {
    let mut router = router
        .fallback(|| async { AppError::Status { status: StatusCode::NOT_FOUND, message: "Not Found".into() } })
        .method_not_allowed_fallback(|| async {
            AppError::Status { status: StatusCode::METHOD_NOT_ALLOWED, message: "Method Not Allowed".into() }
        });
    if !config.request_timeout.is_zero() {
        router = router.layer(from_fn_with_state(config.request_timeout, timeout));
    }
    router = router.layer(DefaultBodyLimit::max(config.body_limit));
    if config.compression {
        router = router.layer(CompressionLayer::new());
    }
    if let Some(cors) = cors(&config.cors_origins) {
        router = router.layer(cors);
    }
    let skip: Arc<[String]> = config.access_log_skip.clone().into();
    router
        .layer(CatchPanicLayer::custom(panic_response))
        .layer(from_fn_with_state(skip, access_log))
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
}

/// `None` when no origin is configured; `*` allows any origin.
pub fn cors(origins: &[String]) -> Option<CorsLayer> {
    if origins.is_empty() {
        return None;
    }
    let allow = if origins.iter().any(|o| o == "*") {
        AllowOrigin::any()
    } else {
        AllowOrigin::list(origins.iter().filter_map(|o| HeaderValue::from_str(o).ok()))
    };
    Some(CorsLayer::new().allow_origin(allow).allow_methods(AnyOrigin).allow_headers(AnyOrigin))
}

fn panic_response(panic: Box<dyn Any + Send + 'static>) -> Response {
    let detail = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or("unknown panic");
    AppError::internal(format!("handler panicked: {detail}")).into_response()
}
