//! Configuration from the environment.
//!
//! Every setting is an env var with a default, read once at start-up into typed structs built
//! with [`env_config!`]. A value that does not parse fails the start-up with the variable's name.

use std::time::Duration;

/// Loads `ENV_FILE` (default `.env`) into the environment if it exists. Variables already set
/// win over the file.
pub fn load_dotenv() {
    let path = std::env::var("ENV_FILE").unwrap_or_else(|_| ".env".to_string());
    let _ = dotenvy::from_path(path);
}

/// Typed readers for one env var each.
pub mod env {
    use anyhow::Context;
    use std::str::FromStr;
    use std::time::Duration;

    /// The raw value, `None` when unset or empty.
    pub fn opt(name: &str) -> Option<String> {
        std::env::var(name).ok().map(|v| v.trim().to_string()).filter(|v| !v.is_empty())
    }

    pub fn string(name: &str, default: &str) -> String {
        opt(name).unwrap_or_else(|| default.to_string())
    }

    /// Any `FromStr` type: numbers, `IpAddr`, enums with a `FromStr` impl...
    pub fn parse<T>(name: &str, default: T) -> anyhow::Result<T>
    where
        T: FromStr,
        T::Err: std::fmt::Display,
    {
        match opt(name) {
            Some(value) => {
                value.parse().map_err(|e| anyhow::anyhow!("{e}")).with_context(|| format!("{name}={value:?}"))
            }
            None => Ok(default),
        }
    }

    /// `1 / true / yes / on` (any case) are true; any other set value is false.
    pub fn boolean(name: &str, default: bool) -> bool {
        opt(name).map_or(default, |v| matches!(v.to_lowercase().as_str(), "1" | "true" | "yes" | "on"))
    }

    /// Comma-separated list, blanks dropped.
    pub fn list(name: &str, default: &str) -> Vec<String> {
        string(name, default).split(',').map(str::trim).filter(|s| !s.is_empty()).map(str::to_string).collect()
    }

    /// Seconds, fractions allowed (`0.5`).
    pub fn secs(name: &str, default: f64) -> anyhow::Result<Duration> {
        let value: f64 = parse(name, default)?;
        Duration::try_from_secs_f64(value).with_context(|| format!("{name}={value} is not a valid number of seconds"))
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
            /// Reads every field from the environment.
            pub fn from_env() -> $crate::anyhow::Result<Self> {
                Ok(Self { $($field: $value,)* })
            }
        }
    )*};
}

env_config! {
    /// The HTTP server and the standard middleware stack.
    HttpConfig {
        /// `HOST`: interface to bind (the gateway spawns the service on loopback).
        host: String = env::string("HOST", "0.0.0.0"),
        /// `PORT`.
        port: u16 = env::parse("PORT", 8000)?,
        /// `UNIX_SOCKET`: bind this Unix socket instead of `HOST:PORT` (set by the gateway).
        unix_socket: Option<String> = env::opt("UNIX_SOCKET"),
        /// `REQUEST_TIMEOUT_SECONDS`: whole-request deadline, answered with 504. `0` disables it.
        request_timeout: Duration = env::secs("REQUEST_TIMEOUT_SECONDS", 30.0)?,
        /// `BODY_LIMIT_BYTES`: largest request body accepted (413 above it).
        body_limit: usize = env::parse("BODY_LIMIT_BYTES", 2 * 1024 * 1024)?,
        /// `CORS_ORIGINS`: comma-separated origins, `*` for any; empty disables CORS.
        cors_origins: Vec<String> = env::list("CORS_ORIGINS", ""),
        /// `COMPRESSION`: gzip responses when the client accepts it.
        compression: bool = env::boolean("COMPRESSION", true),
        /// `ACCESS_LOG_SKIP`: paths with no access-log line.
        access_log_skip: Vec<String> = env::list("ACCESS_LOG_SKIP", "/healthz"),
    }

    /// Logging (see [`crate::telemetry`]).
    LogConfig {
        /// `LOG_LEVEL`: default level of the service's own crates (`RUST_LOG` overrides all).
        level: String = env::string("LOG_LEVEL", "info"),
        /// `LOG_FORMAT`: `text` or `json`.
        format: String = env::string("LOG_FORMAT", "text"),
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
