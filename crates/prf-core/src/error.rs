//! One error type, one JSON shape.
//!
//! Handlers return [`AppResult<T>`]; every failure (a handler's error, a rejected extractor, a
//! timeout, a panic, an unknown route) answers
//!
//! ```json
//! {"status_code": 422, "error": "validation_error", "message": "Validation failed",
//!  "details": [{"loc": "body.title", "message": "must not be empty"}]}
//! ```
//!
//! The uvicorn gateway answers its own failures (backend down or too slow) in the same shape.

use axum::Json;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

pub type AppResult<T> = Result<T, AppError>;

/// One invalid input: where it is (`body.title`, `query.page`, `path.id`) and what is wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct FieldError {
    pub loc: String,
    pub message: String,
}

impl FieldError {
    pub fn new(loc: impl Into<String>, message: impl Into<String>) -> Self {
        Self { loc: loc.into(), message: message.into() }
    }
}

/// The body of every error response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ErrorBody {
    pub status_code: u16,
    /// Stable machine-readable code (`not_found`, `validation_error`...).
    pub error: String,
    /// Human-readable message. Internal errors never leak their detail here.
    pub message: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<FieldError>,
}

#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("{0}")]
    BadRequest(String),
    #[error("{0}")]
    Unauthorized(String),
    #[error("{0}")]
    Forbidden(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    Conflict(String),
    #[error("Validation failed")]
    Validation(Vec<FieldError>),
    #[error("{0}")]
    TooManyRequests(String),
    /// A dependency (database, upstream API) is down: 503.
    #[error("{0}")]
    Unavailable(String),
    /// The request or a dependency took too long: 504.
    #[error("{0}")]
    Timeout(String),
    /// Any other status, for the rare case the variants above do not fit.
    #[error("{message}")]
    Status { status: StatusCode, message: String },
    /// A bug or an unexpected failure: logged in full, answered as a bare 500.
    #[error(transparent)]
    Internal(#[from] anyhow::Error),
}

impl AppError {
    pub fn not_found(what: impl std::fmt::Display) -> Self {
        Self::NotFound(format!("{what} not found"))
    }

    pub fn validation(loc: impl Into<String>, message: impl Into<String>) -> Self {
        Self::Validation(vec![FieldError::new(loc, message)])
    }

    pub fn internal(message: impl std::fmt::Display) -> Self {
        Self::Internal(anyhow::anyhow!("{message}"))
    }

    pub fn status(&self) -> StatusCode {
        match self {
            Self::BadRequest(_) => StatusCode::BAD_REQUEST,
            Self::Unauthorized(_) => StatusCode::UNAUTHORIZED,
            Self::Forbidden(_) => StatusCode::FORBIDDEN,
            Self::NotFound(_) => StatusCode::NOT_FOUND,
            Self::Conflict(_) => StatusCode::CONFLICT,
            Self::Validation(_) => StatusCode::UNPROCESSABLE_ENTITY,
            Self::TooManyRequests(_) => StatusCode::TOO_MANY_REQUESTS,
            Self::Unavailable(_) => StatusCode::SERVICE_UNAVAILABLE,
            Self::Timeout(_) => StatusCode::GATEWAY_TIMEOUT,
            Self::Status { status, .. } => *status,
            Self::Internal(_) => StatusCode::INTERNAL_SERVER_ERROR,
        }
    }

    /// The `error` field of the body.
    pub fn code(&self) -> &'static str {
        match self {
            Self::Validation(_) => "validation_error",
            Self::Internal(_) => "internal_error",
            Self::Timeout(_) => "gateway_timeout",
            other => code_of(other.status()),
        }
    }

    pub fn to_body(&self) -> ErrorBody {
        let (message, details) = match self {
            Self::Internal(_) => ("Internal Server Error".to_string(), Vec::new()),
            Self::Validation(errors) => (self.to_string(), errors.clone()),
            other => (other.to_string(), Vec::new()),
        };
        ErrorBody { status_code: self.status().as_u16(), error: self.code().to_string(), message, details }
    }
}

/// `error` code for a bare status (unknown route, rejected method...).
pub fn code_of(status: StatusCode) -> &'static str {
    match status {
        StatusCode::BAD_REQUEST => "bad_request",
        StatusCode::UNAUTHORIZED => "unauthorized",
        StatusCode::FORBIDDEN => "forbidden",
        StatusCode::NOT_FOUND => "not_found",
        StatusCode::METHOD_NOT_ALLOWED => "method_not_allowed",
        StatusCode::CONFLICT => "conflict",
        StatusCode::PAYLOAD_TOO_LARGE => "payload_too_large",
        StatusCode::UNSUPPORTED_MEDIA_TYPE => "unsupported_media_type",
        StatusCode::UNPROCESSABLE_ENTITY => "validation_error",
        StatusCode::TOO_MANY_REQUESTS => "too_many_requests",
        StatusCode::SERVICE_UNAVAILABLE => "service_unavailable",
        StatusCode::GATEWAY_TIMEOUT => "gateway_timeout",
        s if s.is_server_error() => "internal_error",
        _ => "error",
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let status = self.status();
        match &self {
            Self::Internal(error) => tracing::error!(status = status.as_u16(), "unhandled error: {error:#}"),
            other if status.is_server_error() => tracing::error!(status = status.as_u16(), "{other}"),
            other => tracing::debug!(status = status.as_u16(), "{other}"),
        }
        (status, Json(self.to_body())).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn internal_errors_hide_their_detail() {
        let body = AppError::internal("db password is hunter2").to_body();
        assert_eq!(body.status_code, 500);
        assert_eq!(body.error, "internal_error");
        assert_eq!(body.message, "Internal Server Error");
    }

    #[test]
    fn validation_lists_fields() {
        let body = AppError::validation("body.title", "must not be empty").to_body();
        assert_eq!((body.status_code, body.error.as_str()), (422, "validation_error"));
        assert_eq!(body.details, vec![FieldError::new("body.title", "must not be empty")]);
    }

    #[test]
    fn not_found_message() {
        let error = AppError::not_found("todo 7");
        assert_eq!((error.status(), error.to_string().as_str()), (StatusCode::NOT_FOUND, "todo 7 not found"));
    }
}
