use prf_core::error::AppError;
use uuid::Uuid;

/// The module's errors; the `From` below is the only place that decides their HTTP status.
#[derive(Debug, thiserror::Error)]
pub enum TodoError {
    #[error("todo {0} not found")]
    NotFound(Uuid),
    #[error("a todo titled {0:?} already exists")]
    DuplicateTitle(String),
    #[error("the store is full ({0} items)")]
    Full(usize),
}

impl From<TodoError> for AppError {
    fn from(error: TodoError) -> Self {
        match error {
            TodoError::NotFound(_) => Self::NotFound(error.to_string()),
            TodoError::DuplicateTitle(_) => Self::Conflict(error.to_string()),
            TodoError::Full(_) => Self::Unavailable(error.to_string()),
        }
    }
}
