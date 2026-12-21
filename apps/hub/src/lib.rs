//! Myrlet Hub: authenticated HTTP/SSE control plane and the Worker WSS server.

mod auth;
mod chat_rate;
mod config;
mod control_relay;
mod error;
mod event_stream;
mod http;
mod local_admin;
mod maintenance;
mod mcp;
mod state;
mod wakeup;
pub mod webhooks;
mod ws;

use std::sync::Arc;
use std::time::Duration;

use store::HubStore;
use tokio::net::TcpListener;

pub use config::HubConfig;
pub use error::ConfigError;
pub use event_stream::{EventBroadcaster, LIVE_CAPACITY, REPLAY_CAPACITY};
pub use http::build_router;
pub use mcp::config::{McpConfig, McpOAuthConfig};
pub use state::HubState;
pub use wakeup::spawn_wakeup_loop;

/// Spawn the single outbound webhook dispatcher over the Hub state's bounded queue.
pub fn spawn_webhook_loop(state: &HubState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(state.webhooks.clone().run(state.shutdown_signal()))
}

/// Spawn the single durable MCP Events delivery dispatcher.
pub fn spawn_mcp_event_loop(state: &HubState) -> tokio::task::JoinHandle<()> {
    crate::mcp::events::spawn_loop(state)
}

/// Hub startup or serving failure.
#[derive(Debug, thiserror::Error)]
pub enum HubError {
    #[error(transparent)]
    Config(#[from] ConfigError),
    #[error(transparent)]
    Lock(#[from] protocol::LockError),
    #[error(transparent)]
    Store(#[from] store::StoreError),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("background task {task} stopped unexpectedly: {reason}")]
    Background { task: &'static str, reason: String },
}

/// Take the single-instance lock, then open the Hub store and serve until
/// `SIGTERM` / `SIGINT` completes a bounded drain.
pub async fn serve(config: HubConfig) -> Result<(), HubError> {
    let _lock = protocol::InstanceLock::acquire(&config.home.hub_lock())?;
    let store = HubStore::open(&config.home.hub_database())?;
    // Recover interrupted publication without scanning confirmed Artifact content.
    store
        .reconcile_artifacts(config.home.hub_artifacts_dir(), state::now_ms())
        .await?;
    let state = HubState::new(config.clone(), Arc::new(store));
    // Local Root is available only after the instance lock is held, and lives beside the
    // Hub rather than on any TCP listener.
    let _admin_socket = local_admin::spawn_admin_socket(state.clone())?;
    let listener = TcpListener::bind(config.bind_addr).await?;
    // Report the address the kernel actually assigned, so tests and operators using a
    // wildcard or port-0 `bindAddr` can discover the listening endpoint from the log.
    let bound = listener.local_addr()?;
    tracing::info!(bind = %bound, "myrlet hub listening");
    let mut wakeup = wakeup::spawn_wakeup_loop(&state);
    let mut maintenance = maintenance::spawn_maintenance(&state);
    let mut webhooks = spawn_webhook_loop(&state);
    let mut mcp_events = spawn_mcp_event_loop(&state);
    let mut shutdown = state.shutdown_signal();
    let server = std::future::IntoFuture::into_future(
        axum::serve(listener, build_router(state.clone())).with_graceful_shutdown(async move {
            let _ = shutdown.changed().await;
        }),
    );
    tokio::pin!(server);
    let result = tokio::select! {
        result = &mut server => result.map_err(HubError::from),
        result = &mut wakeup => Err(background_failure("wakeup", result)),
        result = &mut maintenance => Err(background_failure("maintenance", result)),
        result = &mut webhooks => Err(background_failure("webhooks", result)),
        result = &mut mcp_events => Err(background_failure("mcp_event_dispatch", result)),
        () = wait_for_signal() => {
            let timeout = Duration::from_millis(state.config.shutdown_timeout_ms);
            state.begin_shutdown();
            for worker_id in state.online_map() {
                state.disconnect_worker(&worker_id);
            }
            match tokio::time::timeout(timeout, server).await {
                Ok(result) => result.map_err(HubError::from),
                Err(_) => {
                    tracing::warn!("Hub drain deadline reached, outstanding requests may be incomplete");
                    Ok(())
                }
            }
        }
    };
    // Server or background failures also end the timers before releasing the data lock.
    state.begin_shutdown();
    maintenance.abort();
    wakeup.abort();
    webhooks.abort();
    mcp_events.abort();
    local_admin::remove_socket(&state.config.home);
    result
}

/// Turn an unexpected background-task exit into a serving error.
fn background_failure(task: &'static str, result: Result<(), tokio::task::JoinError>) -> HubError {
    let reason = match result {
        Ok(()) => "task exited".to_string(),
        Err(error) => error.to_string(),
    };
    HubError::Background { task, reason }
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
