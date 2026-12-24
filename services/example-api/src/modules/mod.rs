//! One folder per feature: `make new-module SERVICE=<service> NAME=<name>`, or copy `todos/`.

pub mod todos;
// prf:modules (scripts/new-module.sh inserts above this line)

use crate::state::AppState;
use utoipa_axum::router::OpenApiRouter;

pub fn router() -> OpenApiRouter<AppState> {
    let router = OpenApiRouter::new().merge(todos::router());
    // prf:routers (scripts/new-module.sh inserts above this line)
    router
}
