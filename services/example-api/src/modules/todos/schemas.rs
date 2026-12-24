use chrono::{DateTime, Utc};
use prf_core::error::FieldError;
use prf_core::extract::{Checks, Validate};
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

pub const MAX_TITLE_CHARS: usize = 200;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
pub struct Todo {
    pub id: Uuid,
    pub title: String,
    pub done: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateTodo {
    #[schema(example = "Write the README", max_length = 200)]
    pub title: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct UpdateTodo {
    #[schema(max_length = 200)]
    pub title: Option<String>,
    pub done: Option<bool>,
}

fn check_title(mut checks: Checks, title: Option<&str>) -> Checks {
    if let Some(title) = title {
        checks.check(!title.trim().is_empty(), "title", "must not be empty");
        checks.check(title.chars().count() <= MAX_TITLE_CHARS, "title", "must be at most 200 characters");
    }
    checks
}

impl Validate for CreateTodo {
    fn validate(&self) -> Result<(), Vec<FieldError>> {
        check_title(Checks::new("body"), Some(&self.title)).finish()
    }
}

impl Validate for UpdateTodo {
    fn validate(&self) -> Result<(), Vec<FieldError>> {
        let mut checks = check_title(Checks::new("body"), self.title.as_deref());
        checks.check(self.title.is_some() || self.done.is_some(), "", "nothing to update");
        checks.finish()
    }
}
