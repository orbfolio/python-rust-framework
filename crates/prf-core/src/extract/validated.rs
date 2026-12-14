//! `ValidJson<T>`, `ValidQuery<T>`, `ValidPath<T>`: deserialize, then run [`Validate`].

use crate::error::{AppError, FieldError};
use axum::Json;
use axum::extract::{FromRequest, FromRequestParts, Path, Query, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;

/// Business rules on an input, checked after it deserialized. The default accepts anything,
/// so `impl Validate for MyInput {}` is enough for an input with no rule.
pub trait Validate {
    fn validate(&self) -> Result<(), Vec<FieldError>> {
        Ok(())
    }
}

/// Collects field errors under one location prefix (`body`, `query`...).
///
/// ```
/// use prf_core::extract::Checks;
///
/// let title = "";
/// let mut checks = Checks::new("body");
/// checks.check(!title.trim().is_empty(), "title", "must not be empty");
/// checks.check(title.len() <= 200, "title", "must be at most 200 characters");
/// assert_eq!(checks.finish().unwrap_err()[0].loc, "body.title");
/// ```
#[derive(Debug, Default)]
pub struct Checks {
    prefix: String,
    errors: Vec<FieldError>,
}

impl Checks {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self { prefix: prefix.into(), errors: Vec::new() }
    }

    /// Records `message` for `field` unless `ok`.
    pub fn check(&mut self, ok: bool, field: &str, message: impl Into<String>) -> &mut Self {
        if !ok {
            let loc = if self.prefix.is_empty() { field.to_string() } else { format!("{}.{field}", self.prefix) };
            self.errors.push(FieldError::new(loc, message));
        }
        self
    }

    pub fn finish(self) -> Result<(), Vec<FieldError>> {
        if self.errors.is_empty() { Ok(()) } else { Err(self.errors) }
    }
}

/// Maps an axum rejection (status + text) to an [`AppError`].
fn rejection(status: StatusCode, text: String, loc: &str) -> AppError {
    match status {
        StatusCode::UNPROCESSABLE_ENTITY => AppError::validation(loc, text),
        StatusCode::BAD_REQUEST if loc != "body" => AppError::validation(loc, text),
        s if s.is_server_error() => AppError::internal(text),
        s => AppError::Status { status: s, message: text },
    }
}

fn validated<T: Validate>(value: T) -> Result<T, AppError> {
    value.validate().map_err(AppError::Validation)?;
    Ok(value)
}

/// A JSON body (`Content-Type: application/json`) that passed [`Validate`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidJson<T>(pub T);

impl<T, S> FromRequest<S> for ValidJson<T>
where
    T: DeserializeOwned + Validate,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) =
            Json::<T>::from_request(req, state).await.map_err(|r| rejection(r.status(), r.body_text(), "body"))?;
        validated(value).map(Self)
    }
}

/// A query string that passed [`Validate`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidQuery<T>(pub T);

impl<T, S> FromRequestParts<S> for ValidQuery<T>
where
    T: DeserializeOwned + Validate,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Query(value) = Query::<T>::from_request_parts(parts, state)
            .await
            .map_err(|r| rejection(r.status(), r.body_text(), "query"))?;
        validated(value).map(Self)
    }
}

/// Path parameters (`/todos/{id}`) that passed [`Validate`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidPath<T>(pub T);

impl<T, S> FromRequestParts<S> for ValidPath<T>
where
    T: DeserializeOwned + Validate + Send,
    S: Send + Sync,
{
    type Rejection = AppError;

    async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
        let Path(value) = Path::<T>::from_request_parts(parts, state)
            .await
            .map_err(|r| rejection(r.status(), r.body_text(), "path"))?;
        validated(value).map(Self)
    }
}

macro_rules! no_rules {
    ($($ty:ty),*) => {$(impl Validate for $ty {})*};
}
no_rules!(String, uuid::Uuid, bool, u8, u16, u32, u64, i8, i16, i32, i64, usize, isize, f32, f64, serde_json::Value);
impl<A: Validate, B: Validate> Validate for (A, B) {}
impl<T: Validate> Validate for Vec<T> {
    fn validate(&self) -> Result<(), Vec<FieldError>> {
        let errors: Vec<FieldError> = self.iter().filter_map(|item| item.validate().err()).flatten().collect();
        if errors.is_empty() { Ok(()) } else { Err(errors) }
    }
}
