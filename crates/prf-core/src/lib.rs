//! `prf-core`: the reusable part of the framework (no business logic); see the README.

pub mod config;
pub mod error;
pub mod extract;
pub mod middleware;
pub mod openapi;
pub mod server;
pub mod telemetry;
#[cfg(feature = "testing")]
pub mod testing;

/// Re-exported so the [`env_config!`] macro works in crates that do not depend on anyhow.
pub use anyhow;

/// `GET /healthz`: liveness. The uvicorn gateway waits for it before taking traffic.
pub mod health {
    pub const HEALTH_PATH: &str = "/healthz";

    pub fn router<S: Clone + Send + Sync + 'static>() -> axum::Router<S> {
        axum::Router::new()
            .route(HEALTH_PATH, axum::routing::get(|| async { axum::Json(serde_json::json!({"status": "ok"})) }))
    }
}

/// What handlers and services usually need: `use prf_core::prelude::*;`.
pub mod prelude {
    pub use crate::error::{AppError, AppResult, ErrorBody, FieldError};
    pub use crate::extract::{ClientIp, Page, Pagination, ValidJson, ValidPath, ValidQuery, Validate};
}
