//! `GET /healthz`: liveness. The uvicorn gateway waits for it before taking traffic.

use axum::routing::get;
use axum::{Json, Router};
use serde_json::{Value, json};

pub const HEALTH_PATH: &str = "/healthz";

pub fn router<S: Clone + Send + Sync + 'static>() -> Router<S> {
    Router::new().route(HEALTH_PATH, get(healthz))
}

async fn healthz() -> Json<Value> {
    Json(json!({"status": "ok"}))
}
