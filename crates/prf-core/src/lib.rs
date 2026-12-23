//! `prf-core`: the reusable part of the framework. No business logic lives here.
//!
//! A service built on it has the axum layout (`main.rs` boots, `lib.rs` builds the router,
//! `config.rs`, `state.rs`, `routes.rs`, one folder per feature under `modules/`) and gets from
//! this crate:
//!
//! - [`config`]: `.env` loading, typed env readers and the [`env_config!`] macro;
//! - [`error`]: [`AppError`](error::AppError), one JSON error shape for every failure;
//! - [`extract`]: validated `Json` / `Query` / `Path`, pagination, client IP;
//! - [`middleware`]: request id, access log, timeout, CORS, gzip, body limit, panic guard;
//! - [`openapi`]: `/openapi.json`, `/docs` (Swagger UI) and `/redoc`;
//! - [`health`]: `/healthz`, the probe the uvicorn gateway waits for;
//! - [`server`]: bind TCP or a Unix socket, serve, drain on SIGTERM / Ctrl+C;
//! - [`telemetry`]: `tracing` to stdout as text or JSON, Elastic APM traces, ELK log center.

pub mod config;
pub mod error;
pub mod extract;
pub mod health;
pub mod middleware;
pub mod openapi;
pub mod server;
pub mod telemetry;
#[cfg(feature = "testing")]
pub mod testing;

/// Re-exported so the [`env_config!`] macro works in crates that do not depend on anyhow.
pub use anyhow;

/// What handlers and services usually need: `use prf_core::prelude::*;`.
pub mod prelude {
    pub use crate::error::{AppError, AppResult, ErrorBody, FieldError};
    pub use crate::extract::{ClientIp, Page, Pagination, ValidJson, ValidPath, ValidQuery, Validate};
}
