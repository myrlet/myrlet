//! Online backup capture is serialized against destructive Archive pruning.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use protocol::{sha256_hex, ArchiveMetadata, LifecycleEvent, LifecycleReport, TaskId, WorkerId};
use rusqlite::{Connection, OptionalExtension};
use store::HubStore;

#[path = "common/backup.rs"]
mod backup;
#[path = "common/mod.rs"]
mod common;

use backup::{start_paused_backup, tar_entries};

use common::archive::gzip;
use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;
const OLDER_THAN_MS: i64 = 30 * DAY_MS;
const PRUNE_NOW: i64 = T0 + 31 * DAY_MS;

fn archive_path(store: &HubStore, task_id: &TaskId) -> PathBuf {
    store
        .archives_root()
        .join(format!("{}.gz", task_id.as_str()))
}

async fn seed_old_archive(store: &HubStore, worker: &WorkerId, key: &str) -> (TaskId, Vec<u8>) {
    let task_id = submit(store, key, definition(key)).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let raw = format!("archive bytes for {key}").into_bytes();
    let compressed = gzip(&raw);
    let verified = store::archive::VerifiedArchive::verify(
        compressed.clone(),
        ArchiveMetadata {
            raw_length: raw.len() as u64,
            raw_sha256: sha256_hex(&raw),
        },
    )
    .unwrap();
    store
        .publish_archive(worker.clone(), task_id.clone(), verified, T0 + 2)
        .await
        .unwrap();
    let finished_at = T0 + 1_000;
    store
        .report_lifecycle(
            worker.clone(),
            task_id.clone(),
            LifecycleReport {
                seq: 1,
                observed_at_ms: finished_at,
                event: LifecycleEvent::Finish,
            },
            finished_at,
        )
        .await
        .unwrap();
    (task_id, compressed)
}

fn snapshot_archive_row(
    entries: &BTreeMap<String, Vec<u8>>,
    task_id: &TaskId,
) -> Option<Option<i64>> {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("hub.sqlite");
    std::fs::write(&snapshot, &entries["hub.sqlite"]).unwrap();
    let conn = Connection::open(&snapshot).unwrap();
    conn.query_row(
        "SELECT pruned_at_ms FROM task_archives WHERE task_id=?1",
        [task_id.as_str()],
        |row| row.get::<_, Option<i64>>(0),
    )
    .optional()
    .unwrap()
}

fn archive_prune_stamp(db: &Path, task_id: &TaskId) -> Option<i64> {
    let conn = Connection::open(db).unwrap();
    conn.query_row(
        "SELECT pruned_at_ms FROM task_archives WHERE task_id=?1",
        [task_id.as_str()],
        |row| row.get(0),
    )
    .unwrap()
}

fn artifact_row_exists(db: &Path, task_id: &TaskId, artifact_id: &str) -> bool {
    let conn = Connection::open(db).unwrap();
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_artifacts \
         WHERE task_id=?1 AND artifact_id=?2)",
        rusqlite::params![task_id.as_str(), artifact_id],
        |row| row.get(0),
    )
    .unwrap()
}

/// A prune or retention sweep cannot delete a confirmed Archive or expired Artifact intent
/// while a backup's SQLite snapshot is already taken and file capture is still in progress.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn destructive_pruning_waits_for_backup_file_capture() {
    let dir = tempfile::tempdir().unwrap();
    let hub_dir = dir.path().join("hub");
    let db = hub_dir.join("hub.sqlite");
    let store = Arc::new(HubStore::open(&db).unwrap());
    let (worker, _credential) = enrolled(&store).await;

    // Explicit prune: it blocks while the backup holds the capture gate.
    let (pruned_task, pruned_archive) = seed_old_archive(&store, &worker, "pruned").await;
    let first_output = dir.path().join("backup-before-prune.tar.gz");
    let (pause, backup) = start_paused_backup(&store, &first_output).await;

    let raw = b"archive bytes for pruned";
    let retry = store::archive::VerifiedArchive::verify(
        pruned_archive.clone(),
        ArchiveMetadata {
            raw_length: raw.len() as u64,
            raw_sha256: sha256_hex(raw),
        },
    )
    .unwrap();
    let (entered, paused) = tokio::sync::oneshot::channel();
    let (resume, release) = std::sync::mpsc::channel();
    let hook = std::sync::Mutex::new((Some(entered), release));
    store::test_support::set_archive_io_hook(Arc::new(move || {
        let mut hook = hook.lock().unwrap();
        hook.0.take().unwrap().send(()).unwrap();
        hook.1
            .recv_timeout(std::time::Duration::from_secs(10))
            .unwrap();
    }));
    let publication = store.publish_archive(worker.clone(), pruned_task.clone(), retry, PRUNE_NOW);
    tokio::pin!(publication);
    tokio::select! {
        result = &mut publication => panic!("retry did not pause: {result:?}"),
        result = paused => result.unwrap(),
    }

    // Ordinary Task writes do not take the gate and still commit during capture.
    let live = submit(&store, "during-backup", definition("during backup")).await;
    assert!(store.get_task(live).await.is_ok());

    let prune = store.prune(OLDER_THAN_MS, false, PRUNE_NOW);
    tokio::pin!(prune);
    tokio::select! {
        biased;
        result = &mut prune => panic!("prune finished during backup capture: {result:?}"),
        _ = std::future::ready(()) => {}
    }
    assert!(
        archive_path(&store, &pruned_task).exists(),
        "the referenced archive survives until capture completes"
    );

    pause.release();
    backup.await.unwrap();
    assert!(
        tokio::time::timeout(std::time::Duration::from_millis(100), &mut prune)
            .await
            .is_err()
    );
    resume.send(()).unwrap();
    publication.await.unwrap();
    let summary = prune.await.unwrap();
    assert_eq!(summary.files, 1);
    assert!(!archive_path(&store, &pruned_task).exists());
    assert_eq!(archive_prune_stamp(&db, &pruned_task), Some(PRUNE_NOW));

    let entries = tar_entries(&first_output);
    assert_eq!(
        entries
            .get(&format!("archives/{}.gz", pruned_task.as_str()))
            .map(Vec::as_slice),
        Some(pruned_archive.as_slice()),
        "the backup image contains the archive its database snapshot references"
    );
    assert_eq!(
        snapshot_archive_row(&entries, &pruned_task),
        Some(None),
        "the snapshot predates the prune stamp"
    );

    // Retention: the periodic sweep is gated the same way.
    let (retained_task, retained_archive) = seed_old_archive(&store, &worker, "retained").await;
    let artifacts_root = hub_dir.join("artifacts");
    protocol::ensure_private_dir(&artifacts_root).unwrap();
    store
        .execute_test_sql(format!(
            "INSERT INTO task_artifacts \
             (task_id, artifact_id, name, media_type, size_bytes, sha256, created_at_ms) \
             VALUES ('{}', 'art_old', 'old.txt', 'text/plain', 0, '{}', {T0})",
            retained_task.as_str(),
            "0".repeat(64)
        ))
        .await
        .unwrap();
    let second_output = dir.path().join("backup-before-retention.tar.gz");
    let (pause, backup) = start_paused_backup(&store, &second_output).await;

    let retention = store.prune_retained_with_archive(
        DAY_MS,
        DAY_MS,
        artifacts_root,
        DAY_MS,
        hub_dir.join("archives"),
        Some(OLDER_THAN_MS),
        PRUNE_NOW,
    );
    tokio::pin!(retention);
    tokio::select! {
        biased;
        result = &mut retention => {
            panic!("retention finished during backup capture: {result:?}")
        }
        _ = std::future::ready(()) => {}
    }
    assert!(
        archive_path(&store, &retained_task).exists(),
        "the referenced archive survives until capture completes"
    );
    assert!(
        artifact_row_exists(&db, &retained_task, "art_old"),
        "the expired Artifact intent survives until capture completes"
    );

    pause.release();
    backup.await.unwrap();
    let sweep = retention.await.unwrap();
    assert_eq!(sweep.archives, 1);
    assert_eq!(sweep.artifacts, 1);
    assert!(!archive_path(&store, &retained_task).exists());
    assert!(!artifact_row_exists(&db, &retained_task, "art_old"));
    assert_eq!(archive_prune_stamp(&db, &retained_task), Some(PRUNE_NOW));

    let entries = tar_entries(&second_output);
    assert_eq!(
        entries
            .get(&format!("archives/{}.gz", retained_task.as_str()))
            .map(Vec::as_slice),
        Some(retained_archive.as_slice()),
        "the backup image contains the archive its database snapshot references"
    );
    assert_eq!(snapshot_archive_row(&entries, &retained_task), Some(None));
}
