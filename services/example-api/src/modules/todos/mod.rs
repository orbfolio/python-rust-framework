//! Example feature module, in layers that each depend only on the one below: `handlers` (HTTP and
//! OpenAPI annotations), `schemas` (request / response types and their validation), `service`
//! (business rules, no HTTP types), `repository` (storage: in memory here), `error` (mapped to
//! `AppError` once).

mod error;
mod handlers;
pub mod repository;
pub mod schemas;
pub mod service;

pub use error::TodoError;
pub use repository::TodoRepository;
pub use service::TodoService;

use crate::state::AppState;
use utoipa_axum::{router::OpenApiRouter, routes};

pub const TAG: &str = "todos";

pub fn router() -> OpenApiRouter<AppState> {
    let collection = routes!(handlers::list, handlers::create);
    OpenApiRouter::new().routes(collection).routes(routes!(handlers::get_one, handlers::update, handlers::delete))
}
