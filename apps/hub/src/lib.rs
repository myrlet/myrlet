//! Myrlet Hub: authenticated HTTP/SSE control plane and the Worker WSS server.

pub mod auth;
pub mod config;
pub mod error;
pub mod http;
pub mod maintenance;
pub mod state;
pub mod wakeup;
pub mod ws;

use std::sync::Arc;
use std::time::Duration;

use myrlet_store::HubStore;
use tokio::net::TcpListener;

pub use config::HubConfig;
use config::MAX_CONCURRENT_REQUESTS;
pub use error::ConfigError;
pub use http::build_router;
pub use state::HubState;

/// Hub startup or serving failure.
#[derive(Debug, thiserror::Error)]
pub enum HubError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Lock(#[from] myrlet_protocol::LockError),
    #[error(transparent)]
    Store(#[from] myrlet_store::StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// Take the single-instance lock, then open the Hub store and serve until
/// `SIGTERM` / `SIGINT` completes a bounded drain.
pub async fn serve(config: HubConfig) -> Result<(), HubError> {
    let _lock = myrlet_protocol::InstanceLock::acquire(&config.home.hub_lock())?;
    let store = HubStore::open(&config.home.hub_database())?;
    let hub_id = store.hub_id().await?;
    let state = HubState::new(config.clone(), Arc::new(store), hub_id);
    let listener = TcpListener::bind(config.bind_addr).await?;
    tracing::info!(bind = %config.bind_addr, hub_id = %state.hub_id, "myrlet hub listening");
    wakeup::spawn_wakeup_loop(&state);
    maintenance::spawn_maintenance(&state);
    axum::serve(listener, build_router(state.clone()))
        .with_graceful_shutdown(shutdown_signal(state))
        .await?;
    Ok(())
}

async fn shutdown_signal(state: HubState) {
    wait_for_signal().await;
    tracing::info!("shutdown signal received; draining in-flight commands");
    state.begin_shutdown();
    let timeout = Duration::from_millis(state.config.shutdown_timeout_ms);
    let deadline = tokio::time::Instant::now() + timeout;
    while state.command_permits.available_permits() < MAX_CONCURRENT_REQUESTS
        && tokio::time::Instant::now() < deadline
    {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    for worker_id in state.online_map() {
        state.disconnect_worker(&worker_id);
    }
}

async fn wait_for_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut terminate = match signal(SignalKind::terminate()) {
            Ok(terminate) => terminate,
            Err(error) => {
                tracing::error!(
                    %error,
                    "shutdown signal registration failed; the Hub keeps running"
                );
                std::future::pending::<()>().await;
                return;
            }
        };
        let ctrl_c = tokio::signal::ctrl_c();
        tokio::pin!(ctrl_c);
        tokio::select! {
            _ = terminate.recv() => {}
            result = &mut ctrl_c => {
                if let Err(error) = result {
                    tracing::error!(
                        %error,
                        "shutdown signal registration failed; the Hub keeps running"
                    );
                    std::future::pending::<()>().await;
                }
            }
        }
        return;
    }
    #[cfg(not(unix))]
    {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(
                %error,
                "shutdown signal registration failed; the Hub keeps running"
            );
            std::future::pending::<()>().await;
        }
    }
}
