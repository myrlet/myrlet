//! Bounded due-Schedule checks and independent, less frequent retention sweeps.

use std::time::Duration;

use tokio::task::JoinHandle;

use crate::config::{
    ARTIFACT_UPLOAD_RETENTION_MS, IDEMPOTENCY_RETENTION_MS, PAIRING_CODE_RETENTION_MS,
};
use crate::state::{now_ms, HubState};
use store::schedules::DueScheduleCursor;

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
        // failing earliest Schedule cannot starve later due work. The cursor is not
        // durable: a restart simply starts a fresh pass.
        let mut due_cursor: Option<DueScheduleCursor> = None;
        let artifacts_root = state.config.home.hub_artifacts_dir();
        let archives_root = state.config.home.hub_archives_dir();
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
            if let Err(error) = run_retention_sweep(&state, &artifacts_root, &archives_root).await {
                tracing::warn!(%error, "retention sweep failed");
            }
        }
    })
}

/// Run one retention sweep. A runtime-settings read failure skips only the archive file
/// retention interval for this sweep; the other bookkeeping and Artifact cleanup still run.
async fn run_retention_sweep(
    state: &HubState,
    artifacts_root: &std::path::Path,
    archives_root: &std::path::Path,
) -> Result<store::RetentionSweep, store::StoreError> {
    // Re-read the runtime override on every sweep so archiveRetentionDays changes
    // take effect without a Hub restart.
    let archive_retention_ms = match state.runtime_settings().await {
        Ok(settings) => settings.archive_retention_days.value.map(|days| {
            i64::try_from(days.saturating_mul(24 * 60 * 60 * 1_000)).unwrap_or(i64::MAX)
        }),
        Err(error) => {
            tracing::warn!(
                %error,
                "runtime settings load failed; skipping archive retention for this sweep"
            );
            None
        }
    };
    state
        .store
        .prune_retained_with_archive(
            PAIRING_CODE_RETENTION_MS,
            IDEMPOTENCY_RETENTION_MS,
            artifacts_root.to_path_buf(),
            ARTIFACT_UPLOAD_RETENTION_MS,
            archives_root.to_path_buf(),
            archive_retention_ms,
            now_ms(),
        )
        .await
}

/// Fire due Schedules. Selecting a candidate grants no authority; each fire rechecks the
/// row, creates one normal Task from its template, and records the occurrence identity in
/// one transaction.
async fn release_due(state: &HubState, cursor: &mut Option<DueScheduleCursor>) {
    let page = match state.store.due_schedule_ids(now_ms(), cursor.clone()).await {
        Ok(page) => page,
        Err(error) => {
            tracing::warn!(%error, "due schedule query failed");
            return;
        }
    };
    // A short or empty page ended this pass; the next tick starts from the earliest due
    // Schedule again.
    *cursor = page.resume_after;
    for id in page.ids {
        if state.is_shutting_down() {
            break;
        }
        match state.store.fire_schedule(id.clone(), now_ms()).await {
            Ok(events) => {
                let queued = events
                    .iter()
                    .any(|event| event.kind == store::tasks::EVENT_TASK_QUEUED);
                state.publish_events(events);
                if queued {
                    crate::wakeup::request_wakeup(state);
                }
            }
            Err(error) => tracing::warn!(%id, %error, "scheduled Task release rolled back"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::HubConfig;
    use std::sync::Arc;

    #[tokio::test]
    async fn runtime_settings_failure_skips_only_archive_retention() {
        let home = tempfile::tempdir().unwrap();
        let config = HubConfig::load(Some(home.path())).unwrap();
        let store = Arc::new(store::HubStore::open_in_memory().unwrap());
        let state = HubState::new(config, store);
        state
            .store
            .execute_test_sql(
                "INSERT INTO enrollment_codes \
                 (code_sha256, suggested_worker_id, expires_at_ms, consumed_at_ms, created_at_ms) \
                 VALUES ('0000000000000000000000000000000000000000000000000000000000000000', NULL, 0, NULL, 0); \
                 INSERT INTO idempotency_keys \
                 (op, caller, key, request_sha256, response_json, created_at_ms) \
                 VALUES ('test', 'caller', 'key', 'digest', '{}', 0); \
                 UPDATE hub_settings SET mcp_oauth_allowed_subjects_json = 'not-json' WHERE singleton = 1;"
                    .to_owned(),
            )
            .await
            .unwrap();
        assert!(state.runtime_settings().await.is_err());

        let sweep = run_retention_sweep(
            &state,
            &state.config.home.hub_artifacts_dir(),
            &state.config.home.hub_archives_dir(),
        )
        .await
        .unwrap();

        assert_eq!(sweep.pairing_codes, 1);
        assert_eq!(sweep.idempotency_keys, 1);
        assert_eq!(sweep.archives, 0);
    }
}
