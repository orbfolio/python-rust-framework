//! Business rules. Takes and returns plain types: no axum here, so it is callable from
//! handlers, jobs, consumers and tests alike.

use super::error::TodoError;
use super::repository::TodoRepository;
use super::schemas::{CreateTodo, Todo, UpdateTodo};
use chrono::Utc;
use prf_core::extract::{Page, Pagination};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Clone)]
pub struct TodoService {
    repository: Arc<TodoRepository>,
}

impl TodoService {
    pub fn new(repository: Arc<TodoRepository>) -> Self {
        Self { repository }
    }

    pub async fn list(&self, pagination: &Pagination) -> Page<Todo> {
        let (items, total) = self.repository.list(pagination.offset(), pagination.limit()).await;
        Page::new(items, pagination, total as u64)
    }

    pub async fn get(&self, id: Uuid) -> Result<Todo, TodoError> {
        self.repository.get(id).await.ok_or(TodoError::NotFound(id))
    }

    /// Titles are unique, case-insensitively: returns the trimmed title if it is free.
    async fn free_title(&self, title: &str, except: Option<Uuid>) -> Result<String, TodoError> {
        let title = title.trim().to_string();
        if self.repository.title_taken(&title, except).await {
            Err(TodoError::DuplicateTitle(title))
        } else {
            Ok(title)
        }
    }

    pub async fn create(&self, input: CreateTodo) -> Result<Todo, TodoError> {
        let (title, now) = (self.free_title(&input.title, None).await?, Utc::now());
        self.repository
            .insert(Todo { id: Uuid::new_v4(), title, done: input.done, created_at: now, updated_at: now })
            .await
    }

    pub async fn update(&self, id: Uuid, input: UpdateTodo) -> Result<Todo, TodoError> {
        let mut todo = self.get(id).await?;
        if let Some(title) = input.title {
            todo.title = self.free_title(&title, Some(id)).await?;
        }
        todo.done = input.done.unwrap_or(todo.done);
        todo.updated_at = Utc::now();
        self.repository.replace(todo).await
    }

    pub async fn delete(&self, id: Uuid) -> Result<(), TodoError> {
        self.repository.remove(id).await
    }
}
