use crate::modules;
use crate::state::AppState;
use axum::extract::State;
use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};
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
    Router::new()
        .route("/", get(index))
        .merge(api)
        .merge(prf_core::health::router())
        .merge(prf_core::openapi::router(&spec))
        .with_state(state)
}

async fn index(State(state): State<AppState>) -> Json<Value> {
    Json(json!({
        "service": state.config.service_name,
        "version": env!("CARGO_PKG_VERSION"),
        "environment": state.config.environment,
        "docs": prf_core::openapi::SWAGGER_PATH,
    }))
}
