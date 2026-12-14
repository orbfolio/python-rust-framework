//! Extractors that reject with [`AppError`](crate::error::AppError), so a bad input answers in
//! the framework's JSON error shape instead of axum's plain-text rejections.

mod pagination;
mod request_meta;
mod validated;

pub use pagination::{Page, Pagination};
pub use request_meta::{ClientIp, RequestId};
pub use validated::{Checks, ValidJson, ValidPath, ValidQuery, Validate};
