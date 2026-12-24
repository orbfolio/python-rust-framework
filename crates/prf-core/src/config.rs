//! Configuration: every setting is an env var with a default (see `.env.example`), read once at
//! start-up into [`env_config!`](crate::env_config) structs. A value that does not parse fails the start-up.

use std::time::Duration;

/// Loads `ENV_FILE` (default `.env`) if it exists; variables already set win over the file.
pub fn load_dotenv() {
    let _ = dotenvy::from_path(std::env::var("ENV_FILE").unwrap_or_else(|_| ".env".to_string()));
}

/// Typed readers for one env var each; unset and blank values fall back to the default.
pub mod env {
    use anyhow::Context;
    use std::{fmt::Display, str::FromStr, time::Duration};

    pub fn opt(name: &str) -> Option<String> {
        std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    }

    pub fn string(name: &str, default: &str) -> String {
        opt(name).unwrap_or_else(|| default.to_string())
    }

    /// Any `FromStr` type: numbers, `IpAddr`, enums with a `FromStr` impl...
    pub fn parse<T: FromStr<Err: Display>>(name: &str, default: T) -> anyhow::Result<T> {
        opt(name).map_or(Ok(default), |v| {
            v.parse().map_err(|e| anyhow::anyhow!("{e}")).with_context(|| format!("{name}={v:?}"))
        })
    }

    /// `1 / true / yes / on` (any case) are true; any other set value is false.
    pub fn boolean(name: &str, default: bool) -> bool {
        opt(name).map_or(default, |v| matches!(v.to_lowercase().as_str(), "1" | "true" | "yes" | "on"))
    }

    /// Comma-separated list, blanks dropped.
    pub fn list(name: &str, default: &str) -> Vec<String> {
        string(name, default).split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
    }

    /// A credential: like [`opt`], but kept out of `Debug` output.
    pub fn secret(name: &str) -> Option<super::Secret> {
        opt(name).map(super::Secret)
    }

    /// Seconds, fractions allowed (`0.5`).
    pub fn secs(name: &str, default: f64) -> anyhow::Result<Duration> {
        let value: f64 = parse(name, default)?;
        Duration::try_from_secs_f64(value).with_context(|| format!("{name}={value} is not a valid number of seconds"))
    }
}

/// A password or token. `Debug` prints `***`, so a config holding one can still be logged.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(pub String);

impl Secret {
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}

/// Declares config structs whose fields are read from the environment.
///
/// ```
/// use prf_core::{env_config, config::env};
///
/// env_config! {
///     /// Settings of the billing client.
///     BillingConfig {
///         url: String = env::string("BILLING_URL", "http://localhost:9000"),
///         retries: u32 = env::parse("BILLING_RETRIES", 3)?,
///     }
/// }
///
/// let config = BillingConfig::from_env().unwrap();
/// assert_eq!(config.retries, 3);
/// ```
#[macro_export]
macro_rules! env_config {
    ($($(#[$meta:meta])* $name:ident { $($(#[$fmeta:meta])* $field:ident: $ty:ty = $value:expr,)* })*) => {$(
        $(#[$meta])*
        #[derive(Debug, Clone)]
        pub struct $name {
            $($(#[$fmeta])* pub $field: $ty,)*
        }
        impl $name {
            pub fn from_env() -> $crate::anyhow::Result<Self> {
                Ok(Self { $($field: $value,)* })
            }
        }
    )*};
}

/// `ELASTIC_APM_SERVICE_NAME`, else `SERVICE_NAME`: the name APM and the log center report.
fn service_name() -> String {
    env::opt("ELASTIC_APM_SERVICE_NAME").unwrap_or_else(|| env::string("SERVICE_NAME", "prf-service"))
}

env_config! {
    /// The HTTP server and the standard middleware stack.
    HttpConfig {
        host: String = env::string("HOST", "0.0.0.0"),
        port: u16 = env::parse("PORT", 8000)?,
        unix_socket: Option<String> = env::opt("UNIX_SOCKET"),
        request_timeout: Duration = env::secs("REQUEST_TIMEOUT_SECONDS", 30.0)?,
        body_limit: usize = env::parse("BODY_LIMIT_BYTES", 2 * 1024 * 1024)?,
        cors_origins: Vec<String> = env::list("CORS_ORIGINS", ""),
        compression: bool = env::boolean("COMPRESSION", true),
        access_log_skip: Vec<String> = env::list("ACCESS_LOG_SKIP", "/healthz"),
    }

    LogConfig {
        level: String = env::string("LOG_LEVEL", "info"),
        format: String = env::string("LOG_FORMAT", "text"),
        apm: ApmConfig = ApmConfig::from_env()?,
        log_center: LogCenterConfig = LogCenterConfig::from_env()?,
    }

    /// Elastic APM (see [`crate::telemetry`]): on when `ELASTIC_APM_ENABLED` and `ELASTIC_APM_SERVER_URL` are set.
    ApmConfig {
        enabled: bool = env::boolean("ELASTIC_APM_ENABLED", false),
        server_url: Option<String> = env::opt("ELASTIC_APM_SERVER_URL"),
        service_name: String = service_name(),
        secret_token: Option<Secret> = env::secret("ELASTIC_APM_SECRET_TOKEN"),
        environment: String = env::opt("ELASTIC_APM_ENVIRONMENT").unwrap_or_else(|| env::string("APP_ENV", "local")),
    }

    /// The ELK log center (see [`crate::telemetry`]): on when `ENABLE_LOG_CENTER` and `ELK_LOG_NODE` are set.
    LogCenterConfig {
        enabled: bool = env::boolean("ENABLE_LOG_CENTER", false),
        node: Option<String> = env::opt("ELK_LOG_NODE"),
        index_prefix: String = env::opt("ELK_LOG_INDEX_PREFIX")
            .unwrap_or_else(|| format!("logs-{}", env::string("SERVICE_NAME", "prf-service"))),
        user: Option<String> = env::opt("ELK_LOG_USER"),
        password: Option<Secret> = env::secret("ELK_LOG_PASSWORD"),
        level: tracing::Level = log_level("ELK_LOG_LEVEL", tracing::Level::ERROR)?,
        verify_ssl: bool = env::boolean("ELK_LOG_VERIFY_SSL", true),
        service_name: String = service_name(),
        environment: String = env::string("APP_ENV", "local"),
    }
}

/// A level by name, any case; Python's spellings (`WARNING`, `CRITICAL`, `FATAL`) too.
fn log_level(name: &str, default: tracing::Level) -> anyhow::Result<tracing::Level> {
    let Some(value) = env::opt(name) else { return Ok(default) };
    match value.to_uppercase().as_str() {
        "WARNING" => Ok(tracing::Level::WARN),
        "CRITICAL" | "FATAL" => Ok(tracing::Level::ERROR),
        other => other.parse().map_err(|_| anyhow::anyhow!("{name}={value:?} is not a log level")),
    }
}

#[cfg(test)]
mod tests {
    use super::env;

    #[test]
    fn readers_fall_back_to_defaults() {
        assert_eq!(env::string("PRF_TEST_UNSET", "x"), "x");
        assert_eq!(env::parse::<u16>("PRF_TEST_UNSET", 7).ok(), Some(7));
        assert!(env::boolean("PRF_TEST_UNSET", true));
        assert_eq!(env::list("PRF_TEST_UNSET", " a, ,b "), vec!["a", "b"]);
        assert_eq!(env::secs("PRF_TEST_UNSET", 0.5).ok(), Some(std::time::Duration::from_millis(500)));
    }
}
