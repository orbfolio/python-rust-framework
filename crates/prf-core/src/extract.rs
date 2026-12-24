//! Extractors that reject with [`AppError`] (the JSON error shape, not axum's plain text):
//! `ValidJson` / `ValidQuery` / `ValidPath` deserialize then run [`Validate`]; [`Pagination`]
//! reads `?page=&page_size=`; [`ClientIp`] and [`RequestId`] say who is calling.

use crate::error::{AppError, FieldError};
use axum::Json;
use axum::extract::{ConnectInfo, FromRequest, FromRequestParts, Path, Query, Request};
use axum::http::StatusCode;
use axum::http::request::Parts;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use utoipa::{IntoParams, ToSchema};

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

/// Maps an axum rejection (status + text) to an [`AppError`], then runs [`Validate`].
fn validated<T: Validate>(extracted: Result<T, (StatusCode, String)>, loc: &str) -> Result<T, AppError> {
    let value = extracted.map_err(|(status, text)| match status {
        StatusCode::UNPROCESSABLE_ENTITY => AppError::validation(loc, text),
        StatusCode::BAD_REQUEST if loc != "body" => AppError::validation(loc, text),
        s if s.is_server_error() => AppError::internal(text),
        s => AppError::Status { status: s, message: text },
    })?;
    value.validate().map_err(AppError::Validation)?;
    Ok(value)
}

/// A JSON body (`Content-Type: application/json`) that passed [`Validate`].
#[derive(Debug, Clone, Copy, Default)]
pub struct ValidJson<T>(pub T);

impl<T: DeserializeOwned + Validate, S: Send + Sync> FromRequest<S> for ValidJson<T> {
    type Rejection = AppError;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let json = Json::<T>::from_request(req, state).await.map(|Json(v)| v);
        validated(json.map_err(|r| (r.status(), r.body_text())), "body").map(Self)
    }
}

macro_rules! parts_extractors {
    ($($(#[$doc:meta])* $name:ident($inner:ident, $loc:literal) $(+ $bound:ident)?;)*) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, Default)]
        pub struct $name<T>(pub T);

        impl<T: DeserializeOwned + Validate $(+ $bound)?, S: Send + Sync> FromRequestParts<S> for $name<T> {
            type Rejection = AppError;

            async fn from_request_parts(parts: &mut Parts, state: &S) -> Result<Self, Self::Rejection> {
                let value = $inner::<T>::from_request_parts(parts, state).await.map(|$inner(v)| v);
                validated(value.map_err(|r| (r.status(), r.body_text())), $loc).map(Self)
            }
        }
    )*};
}

parts_extractors! {
    /// A query string that passed [`Validate`].
    ValidQuery(Query, "query");
    /// Path parameters (`/todos/{id}`) that passed [`Validate`].
    ValidPath(Path, "path") + Send;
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

pub const MAX_PAGE_SIZE: u32 = 100;

/// Use as `ValidQuery<Pagination>`; it rejects `page < 1` and `page_size` outside `1..=100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, IntoParams)]
#[into_params(parameter_in = Query)]
#[serde(default)]
pub struct Pagination {
    /// Page number, from 1.
    #[param(minimum = 1, default = 1)]
    pub page: u32,
    /// Items per page.
    #[param(minimum = 1, maximum = 100, default = 20)]
    pub page_size: u32,
}

impl Default for Pagination {
    fn default() -> Self {
        Self { page: 1, page_size: 20 }
    }
}

impl Pagination {
    pub fn offset(&self) -> usize {
        (self.page.saturating_sub(1) as usize).saturating_mul(self.limit())
    }

    pub fn limit(&self) -> usize {
        self.page_size as usize
    }
}

impl Validate for Pagination {
    fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut checks = Checks::new("query");
        checks.check(self.page >= 1, "page", "must be at least 1");
        checks.check((1..=MAX_PAGE_SIZE).contains(&self.page_size), "page_size", "must be between 1 and 100");
        checks.finish()
    }
}

/// One page of a list.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub page: u32,
    pub page_size: u32,
    /// Items over all pages.
    pub total: u64,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, pagination: &Pagination, total: u64) -> Self {
        Self { items, page: pagination.page, page_size: pagination.page_size, total }
    }
}

/// The original client's IP: first `X-Forwarded-For` hop (the gateway appends the peer it saw),
/// then `X-Real-IP`, then the socket peer, else `None`. Only trust these headers when the
/// service is reachable through your proxies alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClientIp(pub Option<IpAddr>);

impl ClientIp {
    pub fn from_parts(parts: &Parts) -> Self {
        let header = |name: &str| parts.headers.get(name).and_then(|v| v.to_str().ok());
        let forwarded = header("x-forwarded-for").and_then(|v| v.split(',').next()).and_then(|v| v.trim().parse().ok());
        let real = || header("x-real-ip").and_then(|v| v.trim().parse().ok());
        let peer = || parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
        Self(forwarded.or_else(real).or_else(peer))
    }
}

impl std::fmt::Display for ClientIp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Some(ip) => ip.fmt(f),
            None => f.write_str("-"),
        }
    }
}

/// The request's `x-request-id` (set by the request-id middleware when the caller sent none).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RequestId(pub String);

impl RequestId {
    pub fn from_parts(parts: &Parts) -> Self {
        let id = parts.headers.get(crate::middleware::REQUEST_ID_HEADER).and_then(|v| v.to_str().ok());
        Self(id.unwrap_or_default().to_string())
    }
}

macro_rules! infallible_from_parts {
    ($($name:ident),*) => {$(
        impl<S: Send + Sync> FromRequestParts<S> for $name {
            type Rejection = Infallible;

            async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
                Ok(Self::from_parts(parts))
            }
        }
    )*};
}
infallible_from_parts!(ClientIp, RequestId);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offsets() {
        assert_eq!(Pagination { page: 3, page_size: 10 }.offset(), 20);
        assert_eq!(Pagination::default().offset(), 0);
    }

    #[test]
    fn rejects_out_of_range() {
        let errors = Pagination { page: 0, page_size: 500 }.validate().unwrap_err();
        let locs: Vec<_> = errors.iter().map(|e| e.loc.as_str()).collect();
        assert_eq!(locs, ["query.page", "query.page_size"]);
    }

    fn parts(headers: &[(&str, &str)]) -> Parts {
        let mut builder = axum::http::Request::builder();
        for (k, v) in headers {
            builder = builder.header(*k, *v);
        }
        builder.body(()).map(|r| r.into_parts().0).unwrap_or_else(|_| axum::http::Request::new(()).into_parts().0)
    }

    #[test]
    fn first_forwarded_hop_wins() {
        let p = parts(&[("x-forwarded-for", "203.0.113.9, 10.0.0.1"), ("x-real-ip", "10.0.0.2")]);
        assert_eq!(ClientIp::from_parts(&p).to_string(), "203.0.113.9");
        assert_eq!(ClientIp::from_parts(&parts(&[("x-real-ip", "10.0.0.2")])).to_string(), "10.0.0.2");
        assert_eq!(ClientIp::from_parts(&parts(&[])).to_string(), "-");
    }
}
