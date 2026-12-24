use prf_core::config::{HttpConfig, LogConfig, env};
use prf_core::env_config;

env_config! {
    /// Every setting of the service: add one struct per module (like `TodosConfig`) and a field here.
    AppConfig {
        service_name: String = env::string("SERVICE_NAME", "example-api"),
        environment: String = env::string("APP_ENV", "local"),
        http: HttpConfig = HttpConfig::from_env()?,
        log: LogConfig = LogConfig::from_env()?,
        todos: TodosConfig = TodosConfig::from_env()?,
    }

    TodosConfig {
        max_items: usize = env::parse("TODOS_MAX_ITEMS", 10_000)?,
    }
}
