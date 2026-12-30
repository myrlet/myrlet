//! Hub-local retention pruning: terminal archive cleanup, idempotency expiry, and SQLite
//! space reclamation.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use protocol::{
    sha256_hex, ArchiveMetadata, CancelTaskRequest, CreateSpaceRequest, Dependency, LifecycleEvent,
    LifecycleReport, LocalAdminCommand, PruneSummary, PutDocumentRequest, PutPromptRequest,
    PutRoleRequest, RoleName, RoundEndReason, SpaceId, TaskId, TaskStatus, WorkerId,
    WorkerInventory,
};
use rusqlite::{Connection, OptionalExtension};
use store::access::Coordinator;
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::archive::gzip;
use common::task::{claim_slot, definition, manual_definition, submit, submit_at};
use common::worker::enrolled;
use common::T0;

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
const OLDER_THAN_MS: i64 = 30 * DAY_MS;
const PRUNE_NOW: i64 = T0 + 31 * DAY_MS;

fn file_store() -> (tempfile::TempDir, PathBuf, PathBuf, HubStore) {
    let dir = tempfile::tempdir().unwrap();
    let hub_dir = dir.path().join("hub");
    let db = hub_dir.join("hub.sqlite");
    let store = HubStore::open(&db).unwrap();
    (dir, hub_dir, db, store)
}

struct TestWorker {
    worker: WorkerId,
    next_slot: u32,
}

impl TestWorker {
    async fn new(store: &HubStore) -> Self {
        let (worker, _credential) = enrolled(store).await;
        let inventory: WorkerInventory = serde_json::from_value(serde_json::json!({
            "slots": 16,
            "capabilities": [],
            "executors": [{"kind": "claude", "models": []}],
        }))
        .unwrap();
        store
            .record_inventory(worker.clone(), inventory, T0)
            .await
            .unwrap();
        Self {
            worker,
            next_slot: 1,
        }
    }

    async fn claim(&mut self, store: &HubStore, task_id: &TaskId) {
        let slot = format!("slot-{}", self.next_slot);
        self.next_slot += 1;
        store
            .claim_task(self.worker.clone(), claim_slot(task_id, &slot), T0)
            .await
            .unwrap();
    }
}

fn archive_path(store: &HubStore, task_id: &TaskId) -> PathBuf {
    store
        .archives_root()
        .join(format!("{}.gz", task_id.as_str()))
}

async fn publish(
    store: &HubStore,
    worker: &WorkerId,
    task_id: &TaskId,
    raw: &[u8],
    now_ms: i64,
) -> u64 {
    let compressed = gzip(raw);
    let compressed_len = compressed.len() as u64;
    let verified = store::archive::VerifiedArchive::verify(
        compressed,
        ArchiveMetadata {
            raw_length: raw.len() as u64,
            raw_sha256: sha256_hex(raw),
        },
    )
    .unwrap();
    store
        .publish_archive(worker.clone(), task_id.clone(), verified, now_ms)
        .await
        .unwrap();
    compressed_len
}

fn lifecycle(seq: u64, event: LifecycleEvent, at_ms: i64) -> LifecycleReport {
    LifecycleReport {
        seq,
        observed_at_ms: at_ms,
        event,
    }
}

async fn finish(store: &HubStore, worker: &WorkerId, task_id: &TaskId, at_ms: i64) {
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            lifecycle(1, LifecycleEvent::Finish, at_ms),
            at_ms,
        )
        .await
        .unwrap();
}

async fn cancel(store: &HubStore, task_id: &TaskId, at_ms: i64) {
    store
        .cancel_task(
            format!("cancel-{}", task_id.as_str()),
            task_id.clone(),
            CancelTaskRequest { reason: None },
            Coordinator::admin(),
            at_ms,
        )
        .await
        .unwrap();
}

async fn fail(store: &HubStore, worker: &WorkerId, task_id: &TaskId, at_ms: i64) {
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            lifecycle(
                1,
                LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
                at_ms - 1,
            ),
            at_ms - 1,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            lifecycle(
                2,
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Terminated,
                },
                at_ms,
            ),
            at_ms,
        )
        .await
        .unwrap();
}

async fn idle(store: &HubStore, worker: &WorkerId, task_id: &TaskId, at_ms: i64) {
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            lifecycle(
                1,
                LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
                at_ms - 1,
            ),
            at_ms - 1,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            lifecycle(
                2,
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Idle,
                },
                at_ms,
            ),
            at_ms,
        )
        .await
        .unwrap();
}

fn sqlite_bytes(hub_dir: &Path) -> u64 {
    ["hub.sqlite", "hub.sqlite-wal"]
        .iter()
        .filter_map(|name| fs::metadata(hub_dir.join(name)).ok())
        .map(|metadata| metadata.len())
        .sum()
}

fn count_expired_idempotency_keys(db: &Path, now_ms: i64) -> u64 {
    let conn = Connection::open(db).unwrap();
    let count: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM idempotency_keys WHERE created_at_ms < ?1",
            [now_ms - store::idempotency::RETENTION_MS],
            |row| row.get(0),
        )
        .unwrap();
    u64::try_from(count).unwrap()
}

fn idempotency_key_exists(db: &Path, key: &str) -> bool {
    let conn = Connection::open(db).unwrap();
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM idempotency_keys WHERE key = ?1)",
        [key],
        |row| row.get(0),
    )
    .unwrap()
}

fn archive_metadata(db: &Path, task_id: &TaskId) -> Option<(String, Option<i64>, i64)> {
    let conn = Connection::open(db).unwrap();
    conn.query_row(
        "SELECT storage_path, pruned_at_ms, raw_length FROM task_archives WHERE task_id=?1",
        [task_id.as_str()],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()
    .unwrap()
}

/// A dry run reports every eligible archive and expired idempotency key while changing no
/// file, metadata row, key row, or database byte.
#[tokio::test]
async fn dry_run_reports_eligible_work_without_any_side_effect() {
    let (_dir, hub_dir, db, store) = file_store();
    let mut worker = TestWorker::new(&store).await;

    let old_finished = submit(&store, "old-finished", definition("old finished")).await;
    worker.claim(&store, &old_finished).await;
    let old_finished_bytes = publish(
        &store,
        &worker.worker,
        &old_finished,
        b"old finished",
        T0 + 2,
    )
    .await;
    finish(&store, &worker.worker, &old_finished, T0 + 1_000).await;

    let old_cancelled = submit(&store, "old-cancelled", definition("old cancelled")).await;
    worker.claim(&store, &old_cancelled).await;
    let old_cancelled_bytes = publish(
        &store,
        &worker.worker,
        &old_cancelled,
        b"old cancelled",
        T0 + 2,
    )
    .await;
    cancel(&store, &old_cancelled, T0 + 1_000).await;

    let recent_finished = submit(&store, "recent-finished", definition("recent finished")).await;
    worker.claim(&store, &recent_finished).await;
    publish(
        &store,
        &worker.worker,
        &recent_finished,
        b"recent finished",
        T0 + 2,
    )
    .await;
    finish(&store, &worker.worker, &recent_finished, T0 + 2 * DAY_MS).await;

    let running = submit(&store, "running", definition("running")).await;
    worker.claim(&store, &running).await;
    publish(&store, &worker.worker, &running, b"running", T0 + 2).await;
    store
        .report_lifecycle(
            worker.worker.clone(),
            running.clone(),
            lifecycle(
                1,
                LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
                T0 + 3,
            ),
            T0 + 3,
        )
        .await
        .unwrap();

    let fresh = submit_at(
        &store,
        "fresh-key",
        definition("fresh task"),
        PRUNE_NOW - 60_000,
    )
    .await;

    let archive_paths = [
        archive_path(&store, &old_finished),
        archive_path(&store, &old_cancelled),
        archive_path(&store, &recent_finished),
        archive_path(&store, &running),
    ];
    let before_files: Vec<Vec<u8>> = archive_paths
        .iter()
        .map(|path| fs::read(path).unwrap())
        .collect();
    let expired_before = count_expired_idempotency_keys(&db, PRUNE_NOW);
    assert!(expired_before >= 4, "submitted task keys are old enough");
    let db_bytes_before = sqlite_bytes(&hub_dir);

    let summary = store.prune(OLDER_THAN_MS, true, PRUNE_NOW).await.unwrap();
    assert_eq!(
        summary,
        PruneSummary {
            dry_run: true,
            files: 2,
            idempotency_keys: expired_before,
            bytes_freed: old_finished_bytes + old_cancelled_bytes,
        }
    );

    for (path, bytes) in archive_paths.iter().zip(&before_files) {
        assert_eq!(&fs::read(path).unwrap(), bytes, "{path:?} is unchanged");
    }
    assert_eq!(
        sqlite_bytes(&hub_dir),
        db_bytes_before,
        "dry run writes nothing"
    );
    assert_eq!(
        count_expired_idempotency_keys(&db, PRUNE_NOW),
        expired_before,
        "dry run deletes no idempotency keys"
    );
    assert!(idempotency_key_exists(&db, "fresh-key"));
    for task_id in [&old_finished, &old_cancelled, &recent_finished, &running] {
        assert_eq!(
            archive_metadata(&db, task_id).unwrap().1,
            None,
            "dry run stamps no archive row"
        );
    }
    assert_eq!(
        store.get_task(fresh).await.unwrap().status,
        TaskStatus::Queued
    );
}

/// A real prune deletes only archives of old terminal Tasks, retains every metadata and Task
/// row, protects active Tasks, and is idempotent when re-run.
#[tokio::test]
async fn real_prune_cleans_old_terminal_archives_and_protects_active_tasks() {
    let (_dir, _hub_dir, db, store) = file_store();
    let mut worker = TestWorker::new(&store).await;

    let old_finished = submit(&store, "old-finished", definition("old finished")).await;
    worker.claim(&store, &old_finished).await;
    publish(
        &store,
        &worker.worker,
        &old_finished,
        b"old finished",
        T0 + 2,
    )
    .await;
    finish(&store, &worker.worker, &old_finished, T0 + 1_000).await;

    let old_failed = submit(&store, "old-failed", definition("old failed")).await;
    worker.claim(&store, &old_failed).await;
    publish(&store, &worker.worker, &old_failed, b"old failed", T0 + 2).await;
    fail(&store, &worker.worker, &old_failed, T0 + 1_000).await;

    let old_cancelled = submit(&store, "old-cancelled", definition("old cancelled")).await;
    worker.claim(&store, &old_cancelled).await;
    publish(
        &store,
        &worker.worker,
        &old_cancelled,
        b"old cancelled",
        T0 + 2,
    )
    .await;
    cancel(&store, &old_cancelled, T0 + 1_000).await;

    let missing_file = submit(&store, "missing-file", definition("missing file")).await;
    worker.claim(&store, &missing_file).await;
    publish(
        &store,
        &worker.worker,
        &missing_file,
        b"missing file",
        T0 + 2,
    )
    .await;
    finish(&store, &worker.worker, &missing_file, T0 + 1_000).await;
    fs::remove_file(archive_path(&store, &missing_file)).unwrap();

    let boundary = submit(&store, "boundary", definition("boundary")).await;
    worker.claim(&store, &boundary).await;
    publish(&store, &worker.worker, &boundary, b"boundary", T0 + 2).await;
    finish(&store, &worker.worker, &boundary, T0 + DAY_MS).await;

    let recent = submit(&store, "recent", definition("recent")).await;
    worker.claim(&store, &recent).await;
    publish(&store, &worker.worker, &recent, b"recent", T0 + 2).await;
    finish(&store, &worker.worker, &recent, T0 + 2 * DAY_MS).await;

    let running = submit(&store, "running", definition("running")).await;
    worker.claim(&store, &running).await;
    publish(&store, &worker.worker, &running, b"running", T0 + 2).await;
    store
        .report_lifecycle(
            worker.worker.clone(),
            running.clone(),
            lifecycle(
                1,
                LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
                T0 + 3,
            ),
            T0 + 3,
        )
        .await
        .unwrap();

    let idle_task = submit(&store, "idle", manual_definition("idle")).await;
    worker.claim(&store, &idle_task).await;
    publish(&store, &worker.worker, &idle_task, b"idle", T0 + 2).await;
    idle(&store, &worker.worker, &idle_task, T0 + 3).await;

    let queued = submit(&store, "queued", definition("queued")).await;
    let mut held_definition = definition("held");
    held_definition.dependencies = vec![Dependency::finished(queued.clone())];
    let held = submit(&store, "held", held_definition).await;

    let expired = count_expired_idempotency_keys(&db, PRUNE_NOW);
    assert!(expired > 0);
    let summary = store.prune(OLDER_THAN_MS, false, PRUNE_NOW).await.unwrap();
    assert!(!summary.dry_run);
    assert_eq!(summary.files, 3, "three old archives have files to remove");
    assert!(summary.bytes_freed > 0);
    assert_eq!(summary.idempotency_keys, expired);
    assert_eq!(count_expired_idempotency_keys(&db, PRUNE_NOW), 0);

    for (task_id, read_bytes) in [
        (&old_finished, b"old finished".as_slice()),
        (&old_failed, b"old failed".as_slice()),
        (&old_cancelled, b"old cancelled".as_slice()),
    ] {
        let path = archive_path(&store, task_id);
        assert!(!path.exists(), "{path:?} is removed");
        assert!(store.read_archive(task_id.clone()).await.unwrap().is_none());
        let (storage_path, pruned_at, raw_length) = archive_metadata(&db, task_id).unwrap();
        assert_eq!(storage_path, format!("{}.gz", task_id.as_str()));
        assert_eq!(pruned_at, Some(PRUNE_NOW));
        assert_eq!(raw_length, read_bytes.len() as i64);
        assert!(store.get_task(task_id.clone()).await.is_ok());
    }

    assert_eq!(
        archive_metadata(&db, &missing_file).unwrap().1,
        Some(PRUNE_NOW),
        "a missing archive file is still stamped pruned"
    );
    assert!(store
        .read_archive(missing_file.clone())
        .await
        .unwrap()
        .is_none());

    for (task_id, expected) in [
        (&boundary, b"boundary".as_slice()),
        (&recent, b"recent".as_slice()),
        (&running, b"running".as_slice()),
        (&idle_task, b"idle".as_slice()),
    ] {
        assert!(
            archive_path(&store, task_id).exists(),
            "{task_id} is retained"
        );
        assert_eq!(archive_metadata(&db, task_id).unwrap().1, None);
        assert_eq!(
            store
                .read_archive(task_id.clone())
                .await
                .unwrap()
                .unwrap()
                .bytes,
            expected
        );
    }

    assert_eq!(
        store.get_task(running.clone()).await.unwrap().status,
        TaskStatus::Running
    );
    assert_eq!(
        store.get_task(idle_task.clone()).await.unwrap().status,
        TaskStatus::Idle
    );
    assert_eq!(
        store.get_task(queued.clone()).await.unwrap().status,
        TaskStatus::Queued
    );
    assert_eq!(
        store.get_task(held.clone()).await.unwrap().status,
        TaskStatus::Held
    );
    assert_eq!(
        store.get_task(old_failed.clone()).await.unwrap().status,
        TaskStatus::Failed
    );
    assert_eq!(
        store.get_task(old_cancelled.clone()).await.unwrap().status,
        TaskStatus::Cancelled
    );

    let rerun = store.prune(OLDER_THAN_MS, false, PRUNE_NOW).await.unwrap();
    assert_eq!(rerun.files, 0);
    assert_eq!(rerun.idempotency_keys, 0);
    assert_eq!(
        archive_metadata(&db, &old_finished).unwrap().1,
        Some(PRUNE_NOW),
        "a re-run never moves an existing prune stamp"
    );
}

/// Symlinked, permissive, and mismatched-path archive entries fail closed and stay untouched.
#[tokio::test]
async fn prune_never_follows_or_deletes_unsafe_archive_entries() {
    let (dir, _hub_dir, db, store) = file_store();
    let mut worker = TestWorker::new(&store).await;

    let symlinked = submit(&store, "symlinked", definition("symlinked")).await;
    worker.claim(&store, &symlinked).await;
    publish(&store, &worker.worker, &symlinked, b"symlinked", T0 + 2).await;
    finish(&store, &worker.worker, &symlinked, T0 + 1_000).await;

    let permissive = submit(&store, "permissive", definition("permissive")).await;
    worker.claim(&store, &permissive).await;
    publish(&store, &worker.worker, &permissive, b"permissive", T0 + 2).await;
    finish(&store, &worker.worker, &permissive, T0 + 1_000).await;

    let mismatched = submit(&store, "mismatched", definition("mismatched")).await;
    worker.claim(&store, &mismatched).await;
    publish(&store, &worker.worker, &mismatched, b"mismatched", T0 + 2).await;
    finish(&store, &worker.worker, &mismatched, T0 + 1_000).await;

    let target = dir.path().join("archive-target.gz");
    fs::write(&target, b"do not delete").unwrap();
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    let symlink_path = archive_path(&store, &symlinked);
    fs::remove_file(&symlink_path).unwrap();
    std::os::unix::fs::symlink(&target, &symlink_path).unwrap();

    let permissive_path = archive_path(&store, &permissive);
    fs::set_permissions(&permissive_path, fs::Permissions::from_mode(0o644)).unwrap();

    let mismatched_path = archive_path(&store, &mismatched);
    store
        .execute_test_sql(format!(
            "UPDATE task_archives SET storage_path='elsewhere.gz' WHERE task_id='{}'",
            mismatched.as_str()
        ))
        .await
        .unwrap();

    let summary = store.prune(OLDER_THAN_MS, false, PRUNE_NOW).await.unwrap();
    assert_eq!(summary.files, 0);
    assert_eq!(fs::read(&target).unwrap(), b"do not delete");
    assert!(fs::symlink_metadata(&symlink_path)
        .unwrap()
        .file_type()
        .is_symlink());
    assert!(permissive_path.exists());
    assert!(mismatched_path.exists());
    for task_id in [&symlinked, &permissive, &mismatched] {
        assert_eq!(
            archive_metadata(&db, task_id).unwrap().1,
            None,
            "an unsafe entry is not stamped pruned"
        );
    }
}

/// Expired idempotency keys are removed, a recent key still replays, and a re-run deletes
/// nothing further.
#[tokio::test]
async fn prune_expires_idempotency_keys_without_breaking_recent_replays() {
    let (_dir, _hub_dir, db, store) = file_store();
    let old_definition = definition("idempotent old");
    let old = store
        .create_task(
            "old-idempotency-key".into(),
            old_definition.clone(),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap()
        .0
        .id;

    let recent_definition = definition("idempotent recent");
    let recent = store
        .create_task(
            "recent-idempotency-key".into(),
            recent_definition.clone(),
            store::access::Coordinator::admin(),
            PRUNE_NOW - 1_000,
        )
        .await
        .unwrap()
        .0
        .id;

    let summary = store.prune(DAY_MS, false, PRUNE_NOW).await.unwrap();
    assert_eq!(summary.files, 0);
    assert_eq!(summary.idempotency_keys, 1);
    assert!(!idempotency_key_exists(&db, "old-idempotency-key"));
    assert!(idempotency_key_exists(&db, "recent-idempotency-key"));

    let replayed = store
        .create_task(
            "recent-idempotency-key".into(),
            recent_definition,
            store::access::Coordinator::admin(),
            PRUNE_NOW + 1,
        )
        .await
        .unwrap();
    assert!(replayed.2, "a recent key still replays");
    assert_eq!(replayed.0.id, recent);

    let reused = store
        .create_task(
            "old-idempotency-key".into(),
            old_definition,
            store::access::Coordinator::admin(),
            PRUNE_NOW + 1,
        )
        .await
        .unwrap();
    assert!(!reused.2, "a pruned key applies as a fresh command");
    assert_ne!(reused.0.id, old);

    let rerun = store.prune(DAY_MS, false, PRUNE_NOW + 2).await.unwrap();
    eprintln!("RERUN SUMMARY: {rerun:?}");
    assert_eq!(rerun.files, 0);
    assert_eq!(rerun.idempotency_keys, 0);
}

/// Manual prune uses a strict idempotency cutoff: an exact-cutoff key retains its replay,
/// then expires as soon as its age exceeds the fixed retention period.
#[tokio::test]
async fn manual_prune_keeps_idempotency_keys_at_the_exact_cutoff() {
    let (_dir, _hub_dir, db, store) = file_store();
    let retention_ms = store::idempotency::RETENTION_MS;
    let cutoff = PRUNE_NOW - retention_ms;

    let older_definition = definition("manual older");
    let older = store
        .create_task(
            "manual-older".into(),
            older_definition,
            store::access::Coordinator::admin(),
            cutoff - 1,
        )
        .await
        .unwrap()
        .0
        .id;
    let boundary_definition = definition("manual boundary");
    let boundary = store
        .create_task(
            "manual-boundary".into(),
            boundary_definition.clone(),
            store::access::Coordinator::admin(),
            cutoff,
        )
        .await
        .unwrap()
        .0
        .id;
    let recent_definition = definition("manual recent");
    let recent = store
        .create_task(
            "manual-recent".into(),
            recent_definition.clone(),
            store::access::Coordinator::admin(),
            PRUNE_NOW,
        )
        .await
        .unwrap()
        .0
        .id;

    let first = store.prune(DAY_MS, false, PRUNE_NOW).await.unwrap();
    assert_eq!(first.files, 0);
    assert_eq!(first.idempotency_keys, 1);
    assert!(!idempotency_key_exists(&db, "manual-older"));
    assert!(idempotency_key_exists(&db, "manual-boundary"));
    assert!(idempotency_key_exists(&db, "manual-recent"));

    let replayed = store
        .create_task(
            "manual-boundary".into(),
            boundary_definition.clone(),
            store::access::Coordinator::admin(),
            PRUNE_NOW + 1,
        )
        .await
        .unwrap();
    assert!(replayed.2);
    assert_eq!(replayed.0.id, boundary);
    let recent_replay = store
        .create_task(
            "manual-recent".into(),
            recent_definition,
            store::access::Coordinator::admin(),
            PRUNE_NOW + 1,
        )
        .await
        .unwrap();
    assert!(recent_replay.2);
    assert_eq!(recent_replay.0.id, recent);
    let reused = store
        .create_task(
            "manual-older".into(),
            definition("manual older"),
            store::access::Coordinator::admin(),
            PRUNE_NOW + 1,
        )
        .await
        .unwrap();
    assert!(!reused.2);
    assert_ne!(reused.0.id, older);

    let second = store.prune(DAY_MS, false, PRUNE_NOW + 1).await.unwrap();
    assert_eq!(second.idempotency_keys, 1);
    assert!(!idempotency_key_exists(&db, "manual-boundary"));
    assert!(idempotency_key_exists(&db, "manual-recent"));
}

/// WAL checkpointing and VACUUM shrink a file-backed database and report the reclaimed bytes.
#[tokio::test]
async fn prune_vacuums_sqlite_and_reports_reclaimed_bytes() {
    let (_dir, hub_dir, db, store) = file_store();
    let mut sql = String::new();
    for index in 0..24 {
        sql.push_str(&format!(
            "INSERT INTO idempotency_keys (op, caller, key, request_sha256, response_json, \
             created_at_ms) VALUES ('op', 'admin', 'bulk-{index}', 'digest', \
             substr(hex(zeroblob(200000)), 1, 200000), {T0});\n"
        ));
    }
    store.execute_test_sql(sql).await.unwrap();

    let before = sqlite_bytes(&hub_dir);
    assert!(
        before > 3 * 1024 * 1024,
        "bulk rows grew the database: {before}"
    );

    let summary = store.prune(DAY_MS, false, T0 + 30 * DAY_MS).await.unwrap();
    assert_eq!(summary.files, 0);
    assert_eq!(summary.idempotency_keys, 24);
    let after = sqlite_bytes(&hub_dir);
    assert_eq!(summary.bytes_freed, before - after);
    assert!(
        summary.bytes_freed > 2 * 1024 * 1024,
        "freed {}",
        summary.bytes_freed
    );
    assert!(after * 2 < before, "after={after} before={before}");
    let wal_len = fs::metadata(hub_dir.join("hub.sqlite-wal"))
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    assert!(wal_len <= 4096, "the WAL is truncated: {wal_len} bytes");

    let conn = Connection::open(&db).unwrap();
    let freelist: i64 = conn
        .query_row("PRAGMA freelist_count", [], |row| row.get(0))
        .unwrap();
    assert_eq!(freelist, 0, "VACUUM leaves no free pages");
}

#[tokio::test]
async fn prune_reclaims_large_legacy_freelist_and_archive_bytes() {
    let (_dir, hub_dir, db, store) = file_store();
    let mut worker = TestWorker::new(&store).await;
    let old = submit(&store, "large-prune", definition("large prune")).await;
    worker.claim(&store, &old).await;
    let archive = publish(&store, &worker.worker, &old, b"archive", T0 + 2).await;
    finish(&store, &worker.worker, &old, T0 + 1_000).await;
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "PRAGMA auto_vacuum=NONE; VACUUM;
         CREATE TABLE scratch(payload BLOB);
         INSERT INTO scratch VALUES (zeroblob(65 * 1024 * 1024));
         DROP TABLE scratch; PRAGMA wal_checkpoint(TRUNCATE);",
    )
    .unwrap();
    let before = sqlite_bytes(&hub_dir);
    let main_before = fs::metadata(&db).unwrap().len();
    let summary = store.prune(DAY_MS, false, PRUNE_NOW).await.unwrap();
    assert!(!archive_path(&store, &old).exists());
    assert!(main_before > fs::metadata(&db).unwrap().len() + 64 * 1024 * 1024);
    assert_eq!(
        summary.bytes_freed,
        archive + before - sqlite_bytes(&hub_dir)
    );
}

#[tokio::test]
async fn prune_does_not_wait_for_a_pinned_wal_reader() {
    let (_dir, hub_dir, db, store) = file_store();
    let reader = Connection::open(db).unwrap();
    reader
        .execute_batch("BEGIN; SELECT COUNT(*) FROM tasks;")
        .unwrap();
    let started = std::time::Instant::now();
    store.prune(DAY_MS, false, PRUNE_NOW).await.unwrap();
    assert!(started.elapsed() < std::time::Duration::from_secs(2));
    let pinned = sqlite_bytes(&hub_dir);
    reader.execute_batch("COMMIT").unwrap();
    let retry = store.prune(DAY_MS, false, PRUNE_NOW).await.unwrap();
    assert!(retry.bytes_freed > 0);
    assert_eq!(retry.bytes_freed, pinned - sqlite_bytes(&hub_dir));
}

/// Credentials, Spaces, Roles, Prompts, and Documents are never touched by prune.
#[tokio::test]
async fn prune_preserves_credentials_spaces_roles_prompts_and_documents() {
    let (_dir, _hub_dir, db, store) = file_store();
    let mut worker = TestWorker::new(&store).await;

    store.issue_admin_credential(T0).await.unwrap();
    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new("retained"),
                name: "Retained".into(),
            },
            T0,
        )
        .await
        .unwrap();
    store
        .put_prompt(
            "retained-prompt".into(),
            PutPromptRequest {
                text: "Keep me.".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let role_request: PutRoleRequest = serde_json::from_value(serde_json::json!({
        "spaceId": "retained",
        "description": "Keep me.",
    }))
    .unwrap();
    store
        .put_role(RoleName::new("retained-role").unwrap(), role_request, T0)
        .await
        .unwrap();
    store
        .put_document(
            "hub:memory".into(),
            PutDocumentRequest {
                markdown: "# Keep me".into(),
                expected_revision: 0,
            },
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();

    let old = submit(&store, "old", definition("old")).await;
    worker.claim(&store, &old).await;
    publish(&store, &worker.worker, &old, b"old", T0 + 2).await;
    finish(&store, &worker.worker, &old, T0 + 1_000).await;

    let summary = store.prune(OLDER_THAN_MS, false, PRUNE_NOW).await.unwrap();
    assert_eq!(summary.files, 1);

    let conn = Connection::open(&db).unwrap();
    let count = |table: &str, predicate: &str| -> i64 {
        conn.query_row(
            &format!("SELECT COUNT(*) FROM {table} WHERE {predicate}"),
            [],
            |row| row.get(0),
        )
        .unwrap()
    };
    assert_eq!(count("admin_credentials", "1=1"), 1);
    assert_eq!(count("spaces", "id='retained'"), 1);
    assert_eq!(count("roles", "name='retained-role'"), 1);
    assert_eq!(count("prompts", "id='retained-prompt'"), 1);
    assert_eq!(count("documents", "id='hub:memory'"), 1);
}

/// The Local Root command intercept returns the prune receipt and publishes no events.
#[tokio::test]
async fn local_admin_prune_returns_a_receipt_and_no_events() {
    let (_dir, _hub_dir, db, store) = file_store();
    let mut worker = TestWorker::new(&store).await;

    let old = submit(&store, "admin-prune", definition("admin prune")).await;
    worker.claim(&store, &old).await;
    publish(&store, &worker.worker, &old, b"admin prune", T0 + 2).await;
    finish(&store, &worker.worker, &old, T0 + 1_000).await;
    let expired = count_expired_idempotency_keys(&db, PRUNE_NOW);

    let command = LocalAdminCommand::Prune {
        older_than_ms: OLDER_THAN_MS,
        dry_run: true,
    };
    let (reply, events) = store.run_local_admin(command, PRUNE_NOW).await.unwrap();
    assert!(events.is_empty());
    assert!(reply.ok);
    assert_eq!(reply.operation, "prune");
    assert_eq!(
        reply.prune,
        Some(PruneSummary {
            dry_run: true,
            files: 1,
            idempotency_keys: expired,
            bytes_freed: fs::metadata(archive_path(&store, &old)).unwrap().len(),
        })
    );
    assert!(reply.message.contains("dry run"), "{}", reply.message);
    assert!(archive_path(&store, &old).exists());

    let command = LocalAdminCommand::Prune {
        older_than_ms: OLDER_THAN_MS,
        dry_run: false,
    };
    let (reply, events) = store.run_local_admin(command, PRUNE_NOW).await.unwrap();
    assert!(events.is_empty());
    assert!(reply.ok);
    assert_eq!(reply.operation, "prune");
    let summary = reply.prune.expect("prune receipt");
    assert!(!summary.dry_run);
    assert_eq!(summary.files, 1);
    assert_eq!(summary.idempotency_keys, expired);
    assert!(summary.bytes_freed >= 1);
    assert!(
        reply.message.contains("pruned 1 archive file"),
        "{}",
        reply.message
    );
    assert!(!archive_path(&store, &old).exists());
    assert_eq!(archive_metadata(&db, &old).unwrap().1, Some(PRUNE_NOW));
}
