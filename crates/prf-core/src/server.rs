//! Bind, serve, drain.

use crate::config::HttpConfig;
use axum::Router;
use std::net::SocketAddr;

/// Serves `router` until SIGTERM or Ctrl+C, then stops accepting and waits for in-flight
/// requests. Binds `UNIX_SOCKET` when set (the gateway's default: no port to collide, no TCP
/// overhead), otherwise `HOST:PORT`.
///
/// Run the service's own cleanup (flush producers, close pools) after this returns.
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
    axum::serve(listener, router.into_make_service_with_connect_info::<SocketAddr>())
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

/// Resolves on Ctrl+C or SIGTERM (what the gateway and container runtimes send).
pub async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut signal) => {
                signal.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        () = ctrl_c => {},
        () = terminate => {},
    }
    tracing::info!("shutdown signal received, draining in-flight requests");
}
