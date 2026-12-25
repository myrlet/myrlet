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
        let mut config = HubConfig::load(Some(home.path())).unwrap();
        config.archive_retention_days = Some(1);
        let store = Arc::new(store::HubStore::open(&config.home.hub_database()).unwrap());
        let state = HubState::new(config, store);
        let seeded_at = now_ms();

        // Seed a real expired archive that retention would delete if runtime settings loaded.
        let definition: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "Archive settings failure",
            "prompt": "keep this archive when settings fail"
        }))
        .unwrap();
        let (task, _, _) = state
            .store
            .create_task(
                "archive-task".to_owned(),
                definition,
                store::access::Coordinator::Admin,
                seeded_at,
            )
            .await
            .unwrap();
        let enrollment = state
            .store
            .create_enrollment_code(Some(600), None, false, seeded_at)
            .await
            .unwrap();
        let pair_request: protocol::PairWorkerRequest = serde_json::from_value(serde_json::json!({
            "enrollmentCode": enrollment.enrollment_code,
        }))
        .unwrap();
        let (paired, _) = state
            .store
            .redeem_pairing_code(pair_request, seeded_at)
            .await
            .unwrap();
        let inventory: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
            "slots": 1,
            "capabilities": [],
            "executors": [{"kind": "claude", "models": []}],
        }))
        .unwrap();
        state
            .store
            .record_inventory(paired.worker_id.clone(), inventory, seeded_at)
            .await
            .unwrap();
        state
            .store
            .approve_worker(paired.worker_id.clone(), seeded_at)
            .await
            .unwrap();
        let claim: protocol::ClaimTaskRequest = serde_json::from_value(serde_json::json!({
            "taskId": task.id,
        }))
        .unwrap();
        state
            .store
            .claim_task(paired.worker_id.clone(), claim, seeded_at)
            .await
            .unwrap();
        let raw = b"expired archive bytes";
        let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        std::io::Write::write_all(&mut encoder, raw).unwrap();
        let verified = store::archive::VerifiedArchive::verify(
            encoder.finish().unwrap(),
            protocol::ArchiveMetadata {
                raw_length: raw.len() as u64,
                raw_sha256: protocol::sha256_hex(raw),
            },
        )
        .unwrap();
        let expired_at = seeded_at - 2 * 24 * 60 * 60 * 1_000;
        state
            .store
            .publish_archive(
                paired.worker_id.clone(),
                task.id.clone(),
                verified,
                expired_at,
            )
            .await
            .unwrap();
        let archive_path = state
            .config
            .home
            .hub_archives_dir()
            .join(format!("{}.gz", task.id.as_str()));
        assert!(archive_path.exists(), "seeded archive file exists");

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
        assert!(
            archive_path.exists(),
            "settings failure must not delete archive"
        );
        assert!(state
            .store
            .open_archive(task.id.clone())
            .await
            .unwrap()
            .is_some());

        // Once settings read succeeds, the same planted archive is eligible and pruned.
        state
            .store
            .execute_test_sql(
                "UPDATE hub_settings SET mcp_oauth_allowed_subjects_json = '[]' WHERE singleton = 1;"
                    .to_owned(),
            )
            .await
            .unwrap();
        let sweep = run_retention_sweep(
            &state,
            &state.config.home.hub_artifacts_dir(),
            &state.config.home.hub_archives_dir(),
        )
        .await
        .unwrap();
        assert_eq!(sweep.archives, 1);
        assert!(!archive_path.exists(), "expired archive is pruned normally");
    }
}
