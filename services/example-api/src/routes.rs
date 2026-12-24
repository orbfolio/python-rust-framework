use crate::{modules, state::AppState};
use axum::{Json, Router, extract::State, routing::get};
use serde_json::json;
use utoipa::OpenApi;
use utoipa_axum::router::OpenApiRouter;

pub const API_PREFIX: &str = "/api/v1";

#[derive(OpenApi)]
#[openapi(tags((name = "todos", description = "Example module: replace with your own")))]
struct ApiDoc;

/// `/`, `/healthz`, `/openapi.json`, `/docs`, `/redoc`, and every module under `/api/v1`.
pub fn router(state: AppState) -> Router {
    let (api, spec) =
        OpenApiRouter::with_openapi(ApiDoc::openapi()).nest(API_PREFIX, modules::router()).split_for_parts();
    let spec = prf_core::openapi::finalize(spec, &state.config.service_name, env!("CARGO_PKG_VERSION"));
    let index = get(|State(state): State<AppState>| async move {
        let (service, environment) = (&state.config.service_name, &state.config.environment);
        let docs = prf_core::openapi::SWAGGER_PATH;
        Json(
            json!({"service": service, "version": env!("CARGO_PKG_VERSION"), "environment": environment, "docs": docs}),
        )
    });
    let router = Router::new().route("/", index).merge(api).merge(prf_core::health::router());
    router.merge(prf_core::openapi::router(&spec)).with_state(state)
}
