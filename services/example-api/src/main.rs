//! Boot only: config -> logging -> state -> serve -> cleanup -> flush telemetry.

use example_api::config::AppConfig;
use example_api::state::AppState;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    prf_core::config::load_dotenv();
    let config = AppConfig::from_env()?;
    let telemetry = prf_core::telemetry::init(&config.log)?;
    tracing::info!(service = %config.service_name, env = %config.environment, "starting");
    let state = AppState::new(config).await?;
    prf_core::server::serve(example_api::build_app(state.clone()), &state.config.http).await?;
    state.shutdown().await;
    tracing::info!("stopped");
    telemetry.shutdown(); // flush APM and the log center
    Ok(())
}
