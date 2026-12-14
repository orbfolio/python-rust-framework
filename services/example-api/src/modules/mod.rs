//! One folder per feature. To add one: `make new-module SERVICE=<service> NAME=<name>`, or
//! create `modules/<name>/` like `todos/` by hand and merge its router below. Its routes,
//! OpenAPI paths and schemas come along.

pub mod todos;
// prf:modules (scripts/new-module.sh inserts above this line)

use crate::state::AppState;
use utoipa_axum::router::OpenApiRouter;

pub fn router() -> OpenApiRouter<AppState> {
    let router = OpenApiRouter::new();
    let router = router.merge(todos::router());
    // prf:routers (scripts/new-module.sh inserts above this line)
    router
}
