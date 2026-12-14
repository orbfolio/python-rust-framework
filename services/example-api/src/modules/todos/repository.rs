//! Storage. In memory here; for a database keep this API and put a pool (sqlx, deadpool...)
//! inside: the service and handlers do not change.

use super::error::TodoError;
use super::schemas::Todo;
use std::collections::HashMap;
use tokio::sync::RwLock;
use uuid::Uuid;

pub struct TodoRepository {
    items: RwLock<HashMap<Uuid, Todo>>,
    max_items: usize,
}

impl TodoRepository {
    pub fn new(max_items: usize) -> Self {
        Self { items: RwLock::new(HashMap::new()), max_items }
    }

    /// One page, oldest first, and the total count.
    pub async fn list(&self, offset: usize, limit: usize) -> (Vec<Todo>, usize) {
        let items = self.items.read().await;
        let mut all: Vec<&Todo> = items.values().collect();
        all.sort_by(|a, b| a.created_at.cmp(&b.created_at).then(a.id.cmp(&b.id)));
        (all.into_iter().skip(offset).take(limit).cloned().collect(), items.len())
    }

    pub async fn get(&self, id: Uuid) -> Option<Todo> {
        self.items.read().await.get(&id).cloned()
    }

    pub async fn title_taken(&self, title: &str, except: Option<Uuid>) -> bool {
        self.items.read().await.values().any(|t| Some(t.id) != except && t.title.eq_ignore_ascii_case(title))
    }

    pub async fn insert(&self, todo: Todo) -> Result<Todo, TodoError> {
        let mut items = self.items.write().await;
        if items.len() >= self.max_items {
            return Err(TodoError::Full(self.max_items));
        }
        items.insert(todo.id, todo.clone());
        Ok(todo)
    }

    pub async fn replace(&self, todo: Todo) -> Result<Todo, TodoError> {
        match self.items.write().await.get_mut(&todo.id) {
            Some(slot) => {
                *slot = todo.clone();
                Ok(todo)
            }
            None => Err(TodoError::NotFound(todo.id)),
        }
    }

    pub async fn remove(&self, id: Uuid) -> Result<(), TodoError> {
        self.items.write().await.remove(&id).map(|_| ()).ok_or(TodoError::NotFound(id))
    }
}
