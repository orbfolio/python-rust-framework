use crate::config::AppConfig;
use crate::modules::todos::{TodoRepository, TodoService};
use axum::extract::FromRef;
use std::sync::Arc;

/// Built once, cloned per request (cheap handles only); `FromRef` lets a handler take just its
/// part (`State<TodoService>`). Add database pools, HTTP clients and producers here.
#[derive(Clone, FromRef)]
pub struct AppState {
    pub config: Arc<AppConfig>,
    pub todos: TodoService,
    // prf:state-fields (scripts/new-module.sh inserts above this line)
}

impl AppState {
    pub async fn new(config: AppConfig) -> anyhow::Result<Self> {
        Ok(Self {
            todos: TodoService::new(Arc::new(TodoRepository::new(config.todos.max_items))),
            // prf:state-init (scripts/new-module.sh inserts above this line)
            config: Arc::new(config),
        })
    }

    /// Runs after the server drained: flush producers, close pools.
    pub async fn shutdown(&self) {}
}
