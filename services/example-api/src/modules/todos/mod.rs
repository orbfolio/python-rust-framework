//! Example feature module. Layers, each depending only on the one below it:
//!
//! ```text
//! handlers.rs    HTTP: extract, call the service, shape the response (+ OpenAPI annotations)
//! schemas.rs     request / response types (serde + utoipa + validation)
//! service.rs     business rules, no HTTP types
//! repository.rs  storage (in memory here; a database in a real service)
//! error.rs       the module's errors, mapped to AppError once
//! ```

mod error;
mod handlers;
pub mod repository;
pub mod schemas;
pub mod service;

pub use error::TodoError;
pub use repository::TodoRepository;
pub use service::TodoService;

use crate::state::AppState;
use utoipa_axum::router::OpenApiRouter;
use utoipa_axum::routes;

pub const TAG: &str = "todos";

pub fn router() -> OpenApiRouter<AppState> {
    OpenApiRouter::new().routes(routes!(handlers::list, handlers::create)).routes(routes!(
        handlers::get_one,
        handlers::update,
        handlers::delete
    ))
}
