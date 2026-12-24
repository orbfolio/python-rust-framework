//! The standard middleware stack. From the outside in: request id, access log, panic guard
//! (JSON 500), CORS, gzip, body limit, timeout (JSON 504); unknown routes / methods: 404 / 405.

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
use std::sync::Arc;
use tower_http::catch_panic::CatchPanicLayer;
use tower_http::compression::CompressionLayer;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};
use tower_http::request_id::{MakeRequestUuid, PropagateRequestIdLayer, SetRequestIdLayer};

pub const REQUEST_ID_HEADER: &str = "x-request-id";

async fn fallback(status: StatusCode, message: &str) -> AppError {
    AppError::Status { status, message: message.into() }
}

/// Adds the fallbacks and the whole standard stack to a finished (stateless) router.
pub fn apply(router: Router, config: &HttpConfig) -> Router {
    let mut router = router
        .fallback(|| fallback(StatusCode::NOT_FOUND, "Not Found"))
        .method_not_allowed_fallback(|| fallback(StatusCode::METHOD_NOT_ALLOWED, "Method Not Allowed"));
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
        .layer(CatchPanicLayer::custom(|panic: Box<dyn std::any::Any + Send>| -> Response {
            let detail =
                panic.downcast_ref::<String>().map(String::as_str).or_else(|| panic.downcast_ref::<&str>().copied());
            AppError::internal(format!("handler panicked: {}", detail.unwrap_or("unknown panic"))).into_response()
        }))
        .layer(from_fn_with_state(skip, access_log))
        .layer(PropagateRequestIdLayer::x_request_id())
        .layer(SetRequestIdLayer::x_request_id(MakeRequestUuid))
}

/// `None` without origins; `*` allows any.
pub fn cors(origins: &[String]) -> Option<CorsLayer> {
    let allow = match origins {
        [] => return None,
        _ if origins.iter().any(|o| o == "*") => AllowOrigin::any(),
        _ => AllowOrigin::list(origins.iter().filter_map(|o| HeaderValue::from_str(o).ok())),
    };
    Some(CorsLayer::new().allow_origin(allow).allow_methods(Any).allow_headers(Any))
}
