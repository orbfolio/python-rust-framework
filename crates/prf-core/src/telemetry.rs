//! `tracing` to stdout, as text (local) or one JSON object per line (log shippers).
//!
//! `RUST_LOG` (full `EnvFilter` syntax) wins; otherwise `LOG_LEVEL` applies to everything, with
//! the chatty HTTP internals held at `warn`.

use crate::config::LogConfig;
use tracing_subscriber::EnvFilter;

pub fn init(config: &LogConfig) -> anyhow::Result<()> {
    let filter = EnvFilter::try_from_default_env().or_else(|_| {
        EnvFilter::try_new(format!("{},hyper=warn,h2=warn,tower=warn,reqwest=warn", config.level.to_lowercase()))
    })?;
    let builder = tracing_subscriber::fmt().with_env_filter(filter).with_file(true).with_line_number(true);
    let result = if config.format.eq_ignore_ascii_case("json") {
        builder.json().with_current_span(true).with_span_list(false).try_init()
    } else {
        builder.try_init()
    };
    result.map_err(|e| anyhow::anyhow!("telemetry init: {e}"))
}
