//! Expire bookkeeping rows and mark terminal Tasks archived.

use std::time::Duration;

use tokio::task::JoinHandle;

use crate::config::{
    ARTIFACT_UPLOAD_RETENTION_MS, IDEMPOTENCY_RETENTION_MS, PAIRING_CODE_RETENTION_MS,
};
use crate::state::{now_ms, HubState};

/// How often the retention sweep runs while the Hub is serving.
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// Start the periodic retention sweep; it stops once the Hub begins shutting down.
pub fn spawn_maintenance(state: &HubState) -> JoinHandle<()> {
    let state = state.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(MAINTENANCE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            ticker.tick().await;
            if state.is_shutting_down() {
                return;
            }
            if let Err(error) = state
                .store
                .prune_retained(
                    PAIRING_CODE_RETENTION_MS,
                    IDEMPOTENCY_RETENTION_MS,
                    state.config.home.hub_artifacts_dir(),
                    ARTIFACT_UPLOAD_RETENTION_MS,
                    now_ms(),
                )
                .await
            {
                tracing::warn!(%error, "retention sweep failed");
            }
        }
    })
}
