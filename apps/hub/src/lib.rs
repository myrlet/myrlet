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
use tokio::task::JoinHandle;

pub use config::HubConfig;
pub use error::ConfigError;
pub use event_stream::{EventBroadcaster, LIVE_CAPACITY, REPLAY_CAPACITY};
pub use http::build_router;
pub use mcp::config::{McpConfig, McpOAuthConfig};
pub use state::HubState;
pub use wakeup::spawn_wakeup_loop;

/// Spawn the single unified outbound Standard Webhooks dispatcher over the Hub state's
/// bounded queue (static `hub.yaml` webhooks and dynamic Remote MCP Events subscriptions).
pub fn spawn_webhook_loop(state: &HubState) -> tokio::task::JoinHandle<()> {
    tokio::spawn(state.webhooks.clone().run(state.shutdown_signal()))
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

/// Dropping `serve` must not detach listeners or timers past the data-root lock.
struct Background<'a> {
    state: &'a HubState,
    admin: JoinHandle<()>,
    wakeup: JoinHandle<()>,
    maintenance: JoinHandle<()>,
    webhooks: JoinHandle<()>,
}

impl Drop for Background<'_> {
    fn drop(&mut self) {
        self.state.begin_shutdown();
        self.admin.abort();
        self.wakeup.abort();
        self.maintenance.abort();
        self.webhooks.abort();
        local_admin::remove_socket(&self.state.config.home);
    }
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
    // Finish fallible TCP setup before spawning the local Root listener.
    let listener = TcpListener::bind(config.bind_addr).await?;
    // Report the address the kernel actually assigned, so tests and operators using a
    // wildcard or port-0 `bindAddr` can discover the listening endpoint from the log.
    let bound = listener.local_addr()?;
    let mut tasks = Background {
        state: &state,
        admin: local_admin::spawn_admin_socket(state.clone())?,
        wakeup: wakeup::spawn_wakeup_loop(&state),
        maintenance: maintenance::spawn_maintenance(&state),
        webhooks: spawn_webhook_loop(&state),
    };
    tracing::info!(bind = %bound, "myrlet hub listening");
    let mut shutdown = state.shutdown_signal();
    let server = std::future::IntoFuture::into_future(
        axum::serve(listener, build_router(state.clone())).with_graceful_shutdown(async move {
            let _ = shutdown.changed().await;
        }),
    );
    tokio::pin!(server);
    tokio::select! {
        result = &mut server => result.map_err(HubError::from),
        result = &mut tasks.admin => Err(background_failure("local admin", result)),
        result = &mut tasks.wakeup => Err(background_failure("wakeup", result)),
        result = &mut tasks.maintenance => Err(background_failure("maintenance", result)),
        result = &mut tasks.webhooks => Err(background_failure("webhooks", result)),
        () = wait_for_signal() => {
            let timeout = Duration::from_millis(state.config.shutdown_timeout_ms);
            state.begin_shutdown();
            let drain = async {
                let (result, _, _, _, _) = tokio::join!(
                    server, &mut tasks.admin, &mut tasks.wakeup,
                    &mut tasks.maintenance, &mut tasks.webhooks
                );
                result
            };
            match tokio::time::timeout(timeout, drain).await {
                Ok(result) => result.map_err(HubError::from),
                Err(_) => {
                    tracing::warn!("Hub drain deadline reached, outstanding requests may be incomplete");
                    Ok(())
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

    #[tokio::test]
    async fn cancelling_serve_removes_the_local_admin_socket_before_unlock() {
        let home = tempfile::tempdir().unwrap();
        let mut config = HubConfig::load(Some(home.path())).unwrap();
        config.bind_addr = "127.0.0.1:0".parse().unwrap();
        let socket = config.home.hub_admin_socket();
        let lock = config.home.hub_lock();
        let mut serving = Box::pin(serve(config));
        tokio::select! {
            result = &mut serving => panic!("early exit: {result:?}"),
            _ = async { while !socket.exists() { tokio::task::yield_now().await; } } => {}
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("listener not ready"),
        }
        drop(serving);
        assert!(!socket.exists());
        let _lock = protocol::InstanceLock::acquire(&lock).unwrap();
    }

    #[tokio::test]
    async fn failed_tcp_bind_does_not_leave_a_local_admin_listener() {
        let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let home = tempfile::tempdir().unwrap();
        let mut config = HubConfig::load(Some(home.path())).unwrap();
        config.bind_addr = occupied.local_addr().unwrap();
        let socket = config.home.hub_admin_socket();
        assert!(
            matches!(serve(config).await, Err(HubError::Io(e)) if e.kind() == std::io::ErrorKind::AddrInUse)
        );
        assert!(!socket.exists());
    }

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
