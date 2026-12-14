//! Bounded due-Draft checks and independent, less frequent retention sweeps.

use std::time::Duration;

use tokio::task::JoinHandle;

use crate::config::{
    ARTIFACT_UPLOAD_RETENTION_MS, IDEMPOTENCY_RETENTION_MS, PAIRING_CODE_RETENTION_MS,
};
use crate::state::{now_ms, HubState};
use store::commands::DueDraftCursor;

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
        // The due scan resumes after the last candidate it returned, so a continuously
        // failing earliest draft cannot starve later healthy due work. The cursor is not
        // durable: a restart simply starts a fresh pass.
        let mut due_cursor: Option<DueDraftCursor> = None;
        while !state.is_shutting_down() {
            tokio::select! {
                biased;
                _ = shutdown.changed() => break,
                _ = ticker.tick() => {},
                _ = due.tick() => {
                    release_due(&state, &mut due_cursor).await;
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
async fn release_due(state: &HubState, cursor: &mut Option<DueDraftCursor>) {
    let page = match state.store.due_draft_ids(now_ms(), cursor.clone()).await {
        Ok(page) => page,
        Err(error) => {
            tracing::warn!(%error, "due draft query failed");
            return;
        }
    };
    // A short or empty page ended this pass; the next tick starts from the earliest due
    // draft again instead of retrying only the same failing prefix.
    *cursor = page.resume_after;
    for id in page.ids {
        if state.is_shutting_down() {
            break;
        }
        match state.store.trigger_due_draft(id.clone(), now_ms()).await {
            Ok(events) => {
                let queued = events
                    .iter()
                    .any(|event| event.kind == store::tasks::EVENT_TASK_QUEUED);
                if let Some(reason) = events
                    .iter()
                    .find_map(|event| event.payload.get("reason")?.as_str())
                {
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
