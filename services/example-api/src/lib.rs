//! The service as a library, so integration tests build the same router `main` serves.
//!
//! ```text
//! main.rs      boot (config, logging, serve, cleanup)
//! config.rs    AppConfig: every setting, from the environment
//! state.rs     AppState: shared clients/services, built once
//! routes.rs    top-level router: /, /healthz, docs, /api/v1/<module>
//! modules/     one folder per feature: handlers, schemas, service, repository, error
//! ```

pub mod config;
pub mod modules;
pub mod routes;
pub mod state;

use axum::Router;
use state::AppState;

/// The full application: routes, then the standard middleware stack from prf-core.
pub fn build_app(state: AppState) -> Router {
    let http = state.config.http.clone();
    prf_core::middleware::apply(routes::router(state), &http)
}
