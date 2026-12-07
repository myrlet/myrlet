//! Myrlet Hub: authenticated HTTP/SSE control plane and the Worker WSS server.

pub mod auth;
pub mod config;
pub mod control_relay;
pub mod error;
pub mod http;
pub mod local_admin;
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
    #[error("background task {task} stopped unexpectedly: {reason}")]
    Background { task: &'static str, reason: String },
}

/// Take the single-instance lock, then open the Hub store and serve until
/// `SIGTERM` / `SIGINT` completes a bounded drain.
pub async fn serve(config: HubConfig) -> Result<(), HubError> {
    let _lock = myrlet_protocol::InstanceLock::acquire(&config.home.hub_lock())?;
    let store = HubStore::open(&config.home.hub_database())?;
    // Reconcile interrupted Artifact uploads/finalization before any read can observe a
    // confirmed row with a missing or unverified file.
    store
        .reconcile_artifacts(config.home.hub_artifacts_dir(), state::now_ms())
        .await?;
    let hub_id = store.hub_id().await?;
    let state = HubState::new(config.clone(), Arc::new(store), hub_id);
    // Local Root is available only after the instance lock is held, and lives beside the
    // Hub rather than on any TCP listener.
    let _admin_socket = local_admin::spawn_admin_socket(state.clone())?;
    let listener = TcpListener::bind(config.bind_addr).await?;
    // Report the address the kernel actually assigned, so tests and operators using a
    // wildcard or port-0 `bindAddr` can discover the listening endpoint from the log.
    let bound = listener.local_addr()?;
    tracing::info!(bind = %bound, hub_id = %state.hub_id, "myrlet hub listening");
    let mut wakeup = wakeup::spawn_wakeup_loop(&state);
    let mut maintenance = maintenance::spawn_maintenance(&state);
    let server = std::future::IntoFuture::into_future(
        axum::serve(listener, build_router(state.clone()))
            .with_graceful_shutdown(shutdown_signal(state.clone())),
    );
    tokio::pin!(server);
    let mut wakeup_running = true;
    let mut maintenance_running = true;
    loop {
        tokio::select! {
            result = &mut server => {
                local_admin::remove_socket(&state.config.home);
                result?;
                return Ok(());
            }
            result = &mut wakeup, if wakeup_running => {
                wakeup_running = false;
                if result.is_err() || !state.is_shutting_down() {
                    return Err(background_failure("wakeup", result));
                }
            }
            result = &mut maintenance, if maintenance_running => {
                maintenance_running = false;
                if result.is_err() || !state.is_shutting_down() {
                    return Err(background_failure("maintenance", result));
                }
            }
        }
    }
}

/// Turn an unexpected background-task exit into a serving error.
fn background_failure(task: &'static str, result: Result<(), tokio::task::JoinError>) -> HubError {
    let reason = match result {
        Ok(()) => "task exited".to_string(),
        Err(error) => error.to_string(),
    };
    HubError::Background { task, reason }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A background task that returns without a shutdown is still an unexpected exit, so
    /// supervision turns it into a serving error rather than silently dropping it.
    #[test]
    fn a_background_task_that_returns_is_a_serving_error() {
        match background_failure("wakeup", Ok(())) {
            HubError::Background { task, reason } => {
                assert_eq!(task, "wakeup");
                assert_eq!(reason, "task exited");
            }
            other => panic!("expected a background failure, got {other:?}"),
        }
    }

    /// A panicking or cancelled background task keeps its reason in the serving error.
    #[tokio::test]
    async fn a_cancelled_background_task_is_a_serving_error() {
        let handle = tokio::spawn(async { std::future::pending::<()>().await });
        handle.abort();
        match background_failure("maintenance", handle.await) {
            HubError::Background { task, reason } => {
                assert_eq!(task, "maintenance");
                assert!(!reason.is_empty(), "the exit reason is preserved");
            }
            other => panic!("expected a background failure, got {other:?}"),
        }
    }
}
