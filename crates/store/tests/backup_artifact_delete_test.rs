//! Online backup capture is serialized against confirmed Artifact deletion.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use protocol::{sha256_hex, ArtifactRegistrationRequest, TaskId};
use rusqlite::Connection;
use store::deliverable::VerifiedArtifact;
use store::HubStore;

#[path = "common/backup.rs"]
mod backup;
#[path = "common/mod.rs"]
mod common;

use backup::{start_paused_backup, tar_entries};

use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

fn stage(root: &Path, bytes: &[u8]) -> VerifiedArtifact {
    use std::io::Write;
    let mut file = tempfile::NamedTempFile::new_in(root).unwrap();
    file.write_all(bytes).unwrap();
    VerifiedArtifact::verify(
        file.into_temp_path(),
        ArtifactRegistrationRequest {
            name: "report.txt".into(),
            media_type: Some("text/plain".into()),
            size_bytes: bytes.len() as u64,
            sha256: sha256_hex(bytes),
            source_round_number: None,
        },
    )
    .unwrap()
}

fn snapshot_has_artifact(
    entries: &BTreeMap<String, Vec<u8>>,
    task_id: &TaskId,
    artifact_id: &str,
) -> bool {
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("hub.sqlite");
    std::fs::write(&snapshot, &entries["hub.sqlite"]).unwrap();
    let conn = Connection::open(&snapshot).unwrap();
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM task_artifacts WHERE task_id=?1 AND artifact_id=?2)",
        rusqlite::params![task_id.as_str(), artifact_id],
        |row| row.get::<_, bool>(0),
    )
    .unwrap()
}

/// Artifact deletion cannot unlink a confirmed file while a backup's SQLite snapshot is
/// already taken and its file capture is still in progress.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backup_serializes_with_artifact_delete() {
    let dir = tempfile::tempdir().unwrap();
    let hub_dir = dir.path().join("hub");
    let db = hub_dir.join("hub.sqlite");
    let artifacts_root = hub_dir.join("artifacts");
    let store = Arc::new(HubStore::open(&db).unwrap());
    protocol::ensure_private_dir(&artifacts_root).unwrap();
    let (worker, _credential) = enrolled(&store).await;

    let task_id = submit(
        &store,
        "artifact-delete-backup",
        definition("artifact delete backup"),
    )
    .await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let bytes = b"artifact bytes that must stay with the backup snapshot".to_vec();
    store
        .publish_artifact(
            artifacts_root.clone(),
            worker.clone(),
            task_id.clone(),
            "art_one".into(),
            stage(&artifacts_root, &bytes),
            T0 + 2,
        )
        .await
        .unwrap();
    let artifact_path = artifacts_root.join(task_id.as_str()).join("art_one");
    assert_eq!(std::fs::read(&artifact_path).unwrap(), bytes);

    let output = dir.path().join("backup-before-delete.tar.gz");
    let (pause, backup) = start_paused_backup(&store, &output).await;

    let delete = store.delete_artifact(
        artifacts_root.clone(),
        worker.clone(),
        task_id.clone(),
        "art_one".into(),
        T0 + 6,
    );
    tokio::pin!(delete);
    tokio::select! {
        biased;
        result = &mut delete => {
            panic!("artifact delete finished during backup capture: {result:?}")
        }
        _ = std::future::ready(()) => {}
    }
    assert!(
        artifact_path.exists(),
        "the confirmed Artifact file survives until backup capture completes"
    );
    assert_eq!(
        store
            .get_task(task_id.clone())
            .await
            .unwrap()
            .deliverable
            .artifacts
            .len(),
        1,
        "the Artifact metadata survives until backup capture completes"
    );

    pause.release();
    backup.await.unwrap();
    let events = delete.await.unwrap();
    assert_eq!(events.len(), 1);

    assert!(
        !artifact_path.exists(),
        "the Artifact file is removed after backup"
    );
    assert!(
        store
            .get_task(task_id.clone())
            .await
            .unwrap()
            .deliverable
            .artifacts
            .is_empty(),
        "the Artifact metadata is removed after backup"
    );

    let entries = tar_entries(&output);
    assert_eq!(
        entries
            .get(&format!("artifacts/{}/art_one", task_id.as_str()))
            .map(Vec::as_slice),
        Some(bytes.as_slice()),
        "the backup image contains the Artifact file its database snapshot references"
    );
    assert!(
        snapshot_has_artifact(&entries, &task_id, "art_one"),
        "the snapshot contained the Artifact row when the file was captured"
    );
}
