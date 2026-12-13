//! Bounded due-Draft checks and independent, less frequent retention sweeps.

use std::time::Duration;

use tokio::task::JoinHandle;

use crate::config::{
    ARTIFACT_UPLOAD_RETENTION_MS, IDEMPOTENCY_RETENTION_MS, PAIRING_CODE_RETENTION_MS,
};
use crate::state::{now_ms, HubState};

/// How often the retention sweep runs while the Hub is serving.
const MAINTENANCE_INTERVAL: Duration = Duration::from_secs(10 * 60);

/// One supervised Hub task owns both timers. Each first tick runs immediately.
pub fn spawn_maintenance(state: &HubState) -> JoinHandle<()> {
    let state = state.clone();
    tokio::spawn(async move {
        let mut ticker = tokio::time::interval(MAINTENANCE_INTERVAL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut due = tokio::time::interval(Duration::from_secs(1));
        due.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut shutdown = state.shutdown_signal();
        while !state.is_shutting_down() {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = ticker.tick() => {},
                _ = due.tick() => {
                    release_due(&state).await;
                    continue;
                }
            }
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

/// Selecting a candidate grants no authority. Each release rechecks the current row.
async fn release_due(state: &HubState) {
    let candidates = match state.store.due_draft_ids(now_ms()).await {
        Ok(ids) => ids,
        Err(error) => {
            tracing::warn!(%error, "due draft query failed");
            return;
        }
    };
    for id in candidates {
        if state.is_shutting_down() {
            break;
        }
        match state.store.trigger_due_draft(id.clone(), now_ms()).await {
            Ok(events) => {
                let queued = events
                    .iter()
                    .any(|event| event.kind == store::tasks::EVENT_TASK_QUEUED);
                if let Some(reason) = events.iter().find_map(|event| {
                    (event.payload.get("scheduleDisarmed")?.as_bool()? )
                        .then(|| event.payload.get("reason")?.as_str()).flatten()
                }) {
                    tracing::warn!(%id, reason, "draft schedule disarmed");
                }
                state.publish_events(events);
                if queued {
                    crate::wakeup::request_wakeup(state);
                }
            }
            Err(error) => tracing::warn!(%id, %error, "scheduled draft release rolled back"),
        }
    }
}
