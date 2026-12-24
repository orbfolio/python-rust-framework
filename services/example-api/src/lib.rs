//! The service as a library, so integration tests build the same router `main` serves:
//! `main.rs` boots, `config.rs` holds every setting, `state.rs` the shared clients and services,
//! `routes.rs` the top-level router, `modules/` one folder per feature.

pub mod config;
pub mod modules;
pub mod routes;
pub mod state;

/// The full application: routes, then the standard middleware stack from prf-core.
pub fn build_app(state: state::AppState) -> axum::Router {
    let http = state.config.http.clone();
    prf_core::middleware::apply(routes::router(state), &http)
}
