//! proxy — HTTP proxy for LLM providers with usage capture.
//!
//! See docs/superpowers/specs/2026-05-02-workspace-and-proxy-mvp-design.md
//! for the design contract.

pub mod adapters;
pub mod application;
pub mod config;
pub mod domain;
pub mod frameworks;

use crate::application::use_cases::HandleMessages;
use std::net::SocketAddr;
use std::sync::Arc;

pub async fn serve(
    addr: SocketAddr,
    use_case: Arc<HandleMessages>,
    admin: frameworks::AdminState,
    muse: frameworks::MuseState,
) -> Result<(), std::io::Error> {
    let app = frameworks::build_router(use_case, admin).merge(frameworks::build_muse_router(muse));
    let listener = tokio::net::TcpListener::bind(addr).await?;
    tracing::info!(address = %addr, "proxy listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    tracing::info!("proxy stopped");
    Ok(())
}

/// Resolve on Ctrl-C or SIGTERM. In a container the proxy is PID 1, and the
/// kernel ignores SIGTERM for a PID 1 with no handler, so `docker stop` would
/// otherwise wait out its grace period and SIGKILL the process.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
    tracing::info!("shutdown signal received; draining connections");
}
