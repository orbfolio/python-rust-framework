#!/usr/bin/env bash
# Adds a feature module to a service and wires it in (modules/mod.rs, state.rs):
#   scripts/new-module.sh example-api invoices
# creates services/example-api/src/modules/invoices/{mod,handlers,schemas,service,error}.rs and
# tests/http_invoices.rs, serving GET /api/v1/invoices and GET /api/v1/invoices/{id}.
set -euo pipefail
cd "$(dirname "$0")/.."

service="${1:-}"; name="${2:-}"
[[ -n "$service" && "$name" =~ ^[a-z][a-z0-9_]*$ ]] || { echo "usage: $0 <service> <module> (module: snake_case)" >&2; exit 2; }
root="services/$service"
dir="$root/src/modules/$name"
[[ -d "$root/src/modules" ]] || { echo "no service at $root" >&2; exit 1; }
[[ -e "$dir" ]] && { echo "$dir already exists" >&2; exit 1; }
grep -q 'prf:modules' "$root/src/modules/mod.rs" || { echo "markers missing in $root/src/modules/mod.rs" >&2; exit 1; }
grep -q 'prf:state-fields' "$root/src/state.rs" || { echo "markers missing in $root/src/state.rs" >&2; exit 1; }

pascal="$(echo "$name" | sed -E 's/(^|_)([a-z0-9])/\U\2/g')"
crate="${service//-/_}"
mkdir -p "$dir" "$root/tests"

cat > "$dir/mod.rs" <<RS
//! \`$name\` feature: handlers (HTTP) -> service (rules) -> storage.

mod error;
mod handlers;
pub mod schemas;
pub mod service;

pub use error::${pascal}Error;
pub use service::${pascal}Service;

use crate::state::AppState;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub const TAG: &str = "$name";

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(handlers::list)).routes(routes!(handlers::get_one))
}
RS

cat > "$dir/error.rs" <<RS
use prf_core::error::AppError;

#[derive(Debug, thiserror::Error)]
pub enum ${pascal}Error {
    #[error("$name item {0} not found")]
    NotFound(u64),
}

impl From<${pascal}Error> for AppError {
    fn from(error: ${pascal}Error) -> Self {
        match error {
            ${pascal}Error::NotFound(_) => Self::NotFound(error.to_string()),
        }
    }
}
RS

cat > "$dir/schemas.rs" <<RS
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct ${pascal}Item {
    pub id: u64,
    pub name: String,
}
RS

cat > "$dir/service.rs" <<RS
//! Business rules, no HTTP types. Hold your repository / client here (as \`Arc\`s).

use super::error::${pascal}Error;
use super::schemas::${pascal}Item;
use prf_core::extract::{Page, Pagination};

#[derive(Clone, Default)]
pub struct ${pascal}Service {}

impl ${pascal}Service {
    pub fn new() -> Self {
        Self {}
    }

    pub async fn list(&self, pagination: &Pagination) -> Page<${pascal}Item> {
        Page::new(Vec::new(), pagination, 0)
    }

    pub async fn get(&self, id: u64) -> Result<${pascal}Item, ${pascal}Error> {
        Err(${pascal}Error::NotFound(id))
    }
}
RS

cat > "$dir/handlers.rs" <<RS
use super::TAG;
use super::schemas::${pascal}Item;
use super::service::${pascal}Service;
use axum::Json;
use axum::extract::State;
use prf_core::prelude::*;

#[utoipa::path(
    get, path = "/$name", tag = TAG,
    params(Pagination),
    responses((status = 200, body = Page<${pascal}Item>), (status = 422, body = ErrorBody)),
)]
pub async fn list(
    State(service): State<${pascal}Service>, ValidQuery(page): ValidQuery<Pagination>,
) -> Json<Page<${pascal}Item>> {
    Json(service.list(&page).await)
}

#[utoipa::path(
    get, path = "/$name/{id}", tag = TAG,
    params(("id" = u64, Path)),
    responses((status = 200, body = ${pascal}Item), (status = 404, body = ErrorBody)),
)]
pub async fn get_one(
    State(service): State<${pascal}Service>, ValidPath(id): ValidPath<u64>,
) -> AppResult<Json<${pascal}Item>> {
    Ok(Json(service.get(id).await?))
}
RS

cat > "$root/tests/http_$name.rs" <<RS
#![expect(clippy::expect_used, reason = "test set-up")]

use $crate::config::AppConfig;
use $crate::state::AppState;
use prf_core::testing::TestClient;

async fn client() -> TestClient {
    let state = AppState::new(AppConfig::from_env().expect("config")).await.expect("state");
    TestClient::new($crate::build_app(state))
}

#[tokio::test]
async fn ${name}_routes_answer() {
    let client = client().await;
    assert_eq!(client.get("/api/v1/$name").await.status, 200);
    assert_eq!(client.get("/api/v1/$name/1").await.status, 404);
}
RS

sed -i "s|^// prf:modules|pub mod $name;\n// prf:modules|" "$root/src/modules/mod.rs"
sed -i "s|^\(\s*\)// prf:routers|\1let router = router.merge($name::router());\n\1// prf:routers|" "$root/src/modules/mod.rs"
sed -i "s|^\(\s*\)// prf:state-fields|\1pub $name: crate::modules::$name::${pascal}Service,\n\1// prf:state-fields|" "$root/src/state.rs"
sed -i "s|^\(\s*\)// prf:state-init|\1$name: crate::modules::$name::${pascal}Service::new(),\n\1// prf:state-init|" "$root/src/state.rs"
cargo fmt -p "$service" >/dev/null 2>&1 || true

echo "created $dir (+ tests/http_$name.rs), wired into modules/mod.rs and state.rs"
echo "  cargo test -p $service"
