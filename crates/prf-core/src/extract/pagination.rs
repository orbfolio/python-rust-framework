//! `?page=&page_size=` in, `Page<T>` out.

use super::{Checks, Validate};
use crate::error::FieldError;
use serde::{Deserialize, Serialize};
use utoipa::{IntoParams, ToSchema};

pub const MAX_PAGE_SIZE: u32 = 100;

const fn first_page() -> u32 {
    1
}
const fn default_page_size() -> u32 {
    20
}

/// Use as `ValidQuery<Pagination>`; it rejects `page < 1` and `page_size` outside `1..=100`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct Pagination {
    /// Page number, from 1.
    #[serde(default = "first_page")]
    #[param(minimum = 1, default = 1)]
    pub page: u32,
    /// Items per page.
    #[serde(default = "default_page_size")]
    #[param(minimum = 1, maximum = 100, default = 20)]
    pub page_size: u32,
}

impl Default for Pagination {
    fn default() -> Self {
        Self { page: first_page(), page_size: default_page_size() }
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
}
