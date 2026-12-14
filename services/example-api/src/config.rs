use prf_core::config::{HttpConfig, LogConfig, env};
use prf_core::env_config;

env_config! {
    /// Every setting of the service. Add one struct per module (like `TodosConfig`) and a
    /// field here; each value comes from an env var with a default.
    AppConfig {
        /// `SERVICE_NAME`: shown in `/`, the docs title and logs.
        service_name: String = env::string("SERVICE_NAME", "example-api"),
        /// `APP_ENV`: local / dev / uat / prod.
        environment: String = env::string("APP_ENV", "local"),
        http: HttpConfig = HttpConfig::from_env()?,
        log: LogConfig = LogConfig::from_env()?,
        todos: TodosConfig = TodosConfig::from_env()?,
    }

    TodosConfig {
        /// `TODOS_MAX_ITEMS`: the store refuses new items past this.
        max_items: usize = env::parse("TODOS_MAX_ITEMS", 10_000)?,
    }
}
