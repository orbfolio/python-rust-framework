//! Bind, serve, drain.

use crate::config::HttpConfig;
use axum::Router;
use std::net::SocketAddr;

/// Serves on `UNIX_SOCKET` (the gateway's default) or `HOST:PORT` until SIGTERM / Ctrl+C,
/// then drains in-flight requests.
pub async fn serve(router: Router, config: &HttpConfig) -> anyhow::Result<()> {
    #[cfg(unix)]
    if let Some(path) = &config.unix_socket {
        let _ = std::fs::remove_file(path); // a socket left by a crashed run
        let listener = tokio::net::UnixListener::bind(path)?;
        tracing::info!("listening on unix:{path}");
        axum::serve(listener, router.into_make_service()).with_graceful_shutdown(shutdown_signal()).await?;
        let _ = std::fs::remove_file(path);
        return Ok(());
    }
    let listener = tokio::net::TcpListener::bind((config.host.as_str(), config.port)).await?;
    tracing::info!("listening on http://{}", listener.local_addr()?);
    let app = router.into_make_service_with_connect_info::<SocketAddr>();
    Ok(axum::serve(listener, app).with_graceful_shutdown(shutdown_signal()).await?)
}

/// Resolves on Ctrl+C or SIGTERM (what the gateway and container runtimes send).
pub async fn shutdown_signal() {
    #[cfg(unix)]
    let terminate = async {
        let Ok(mut signal) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) else {
            return std::future::pending().await;
        };
        signal.recv().await;
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = tokio::signal::ctrl_c() => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received, draining in-flight requests");
}
