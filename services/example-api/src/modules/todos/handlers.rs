//! HTTP layer only: extract, call the service, shape the response. The `#[utoipa::path]`
//! annotations generate `/openapi.json`; the path is relative to where the module is nested.

use super::TAG;
use super::schemas::{CreateTodo, Todo, UpdateTodo};
use super::service::TodoService;
use axum::Json;
use axum::extract::State;
use axum::http::StatusCode;
use prf_core::prelude::*;
use uuid::Uuid;

#[utoipa::path(
    get, path = "/todos", tag = TAG,
    params(Pagination),
    responses((status = 200, body = Page<Todo>), (status = 422, body = ErrorBody)),
)]
pub async fn list(State(todos): State<TodoService>, ValidQuery(page): ValidQuery<Pagination>) -> Json<Page<Todo>> {
    Json(todos.list(&page).await)
}

#[utoipa::path(
    post, path = "/todos", tag = TAG,
    request_body = CreateTodo,
    responses((status = 201, body = Todo), (status = 409, body = ErrorBody), (status = 422, body = ErrorBody)),
)]
pub async fn create(
    State(todos): State<TodoService>,
    ValidJson(input): ValidJson<CreateTodo>,
) -> AppResult<(StatusCode, Json<Todo>)> {
    Ok((StatusCode::CREATED, Json(todos.create(input).await?)))
}

#[utoipa::path(
    get, path = "/todos/{id}", tag = TAG,
    params(("id" = Uuid, Path, description = "Todo id")),
    responses((status = 200, body = Todo), (status = 404, body = ErrorBody)),
)]
pub async fn get_one(State(todos): State<TodoService>, ValidPath(id): ValidPath<Uuid>) -> AppResult<Json<Todo>> {
    Ok(Json(todos.get(id).await?))
}

#[utoipa::path(
    patch, path = "/todos/{id}", tag = TAG,
    params(("id" = Uuid, Path, description = "Todo id")),
    request_body = UpdateTodo,
    responses((status = 200, body = Todo), (status = 404, body = ErrorBody), (status = 409, body = ErrorBody)),
)]
pub async fn update(
    State(todos): State<TodoService>,
    ValidPath(id): ValidPath<Uuid>,
    ValidJson(input): ValidJson<UpdateTodo>,
) -> AppResult<Json<Todo>> {
    Ok(Json(todos.update(id, input).await?))
}

#[utoipa::path(
    delete, path = "/todos/{id}", tag = TAG,
    params(("id" = Uuid, Path, description = "Todo id")),
    responses((status = 204), (status = 404, body = ErrorBody)),
)]
pub async fn delete(State(todos): State<TodoService>, ValidPath(id): ValidPath<Uuid>) -> AppResult<StatusCode> {
    todos.delete(id).await?;
    Ok(StatusCode::NO_CONTENT)
}
