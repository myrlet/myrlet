//! Deliverable parts, Artifact upload/retry/integrity, restart recovery, retention, and Links.

use std::io::Read;

use crate::support::*;
use protocol::{
    ArtifactRegistrationRequest, LinkRegistrationRequest, MAX_ARTIFACTS_PER_TASK,
    MAX_LINKS_PER_TASK,
};
use rusqlite::OptionalExtension;
use store::deliverable::VerifiedArtifact;

fn root(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("artifacts")
}

fn payload() -> Vec<u8> {
    b"the exact artifact bytes\n".repeat(64)
}

fn download_bytes(artifact: store::ArtifactDownload) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut file = artifact.file;
    file.read_to_end(&mut bytes).unwrap();
    bytes
}

fn registration(name: &str, bytes: &[u8]) -> ArtifactRegistrationRequest {
    ArtifactRegistrationRequest {
        name: name.to_string(),
        media_type: Some("text/plain".to_string()),
        size_bytes: bytes.len() as u64,
        sha256: protocol::sha256_hex(bytes),
        source_round_number: None,
    }
}

fn stage(root: &std::path::Path, name: &str, bytes: &[u8]) -> VerifiedArtifact {
    use std::io::Write;
    protocol::ensure_private_dir(root).unwrap();
    let mut file = tempfile::NamedTempFile::new_in(root).unwrap();
    file.write_all(bytes).unwrap();
    VerifiedArtifact::verify(file.into_temp_path(), registration(name, bytes)).unwrap()
}

async fn claimed_task(store: &HubStore, key: &str) -> TaskRecord {
    let _ = enrolled(store).await;
    claimed(store, definition(key), key).await
}

#[tokio::test]
async fn deliverable_parts_update_and_clear_independently() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "independent").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    store
        .record_progress(worker(), record.id.clone(), progress(1, "Build"), T0 + 1)
        .await
        .unwrap();

    store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: None,
                items: Vec::new(),
            },
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(1, Some("# Result")),
            T0 + 2,
        )
        .await
        .unwrap();
    let bytes = payload();
    store
        .publish_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_one".into(),
            stage(&root, "report.txt", &bytes),
            T0 + 3,
        )
        .await
        .unwrap();
    store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_one".into(),
            LinkRegistrationRequest {
                title: Some("Pull request".into()),
                url: "https://example.com/pr/1".into(),
                source_round_number: None,
            },
            T0 + 6,
        )
        .await
        .unwrap();

    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        detail
            .deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# Result")
    );
    assert_eq!(detail.deliverable.artifacts.len(), 1);
    assert_eq!(detail.deliverable.artifacts[0].name, "report.txt");
    assert_eq!(detail.deliverable.links.len(), 1);
    assert_eq!(detail.deliverable.links[0].url, "https://example.com/pr/1");
    assert_eq!(
        detail.status,
        TaskStatus::Running,
        "Deliverable is not a verdict"
    );
    let round = store.task_round(record.id.clone(), 1).await.unwrap();
    assert_eq!(
        round.progress.as_ref().map(|steps| steps[0].title.as_str()),
        Some("Build"),
        "Deliverable writes never change Progress"
    );

    // Clearing the Result leaves Summary, Artifacts, and Links untouched.
    store
        .record_result(worker(), record.id.clone(), result(2, None), T0 + 7)
        .await
        .unwrap();
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert!(detail.deliverable.result.is_none());
    assert_eq!(detail.deliverable.artifacts.len(), 1);
    assert_eq!(detail.deliverable.links.len(), 1);

    // Removing the Link leaves the Artifact and Summary untouched.
    store
        .delete_link(worker(), record.id.clone(), "lnk_one".into(), T0 + 8)
        .await
        .unwrap();
    let detail = store.get_task(record.id).await.unwrap();
    assert!(detail.deliverable.links.is_empty());
    assert_eq!(detail.deliverable.artifacts.len(), 1);
}

#[tokio::test]
async fn publication_is_idempotent_and_rejects_conflicts_and_nonclaimants() {
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "artifact").await;
    let upload = |who, id: &str, body: &[u8]| {
        store.publish_artifact(
            root.clone(),
            who,
            record.id.clone(),
            id.into(),
            stage(&root, "note.txt", body),
            T0,
        )
    };
    assert!(upload(other(), "art_one", b"one").await.is_err());
    assert!(upload(worker(), "art_one", b"one")
        .await
        .unwrap()
        .1
        .is_some());
    assert!(upload(worker(), "art_one", b"one")
        .await
        .unwrap()
        .1
        .is_none());
    assert!(matches!(
        upload(worker(), "art_one", b"two").await,
        Err(StoreError::ArtifactConflict)
    ));
    for i in 1..MAX_ARTIFACTS_PER_TASK {
        upload(worker(), &format!("art_{i}"), b"").await.unwrap();
    }
    assert!(matches!(
        upload(worker(), "art_extra", b"").await,
        Err(StoreError::ArtifactLimitExceeded)
    ));
    store
        .delete_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_1".into(),
            T0,
        )
        .await
        .unwrap();
    let artifact = store
        .read_artifact(root, record.id, "art_one".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(download_bytes(artifact), b"one");
}

#[tokio::test]
async fn incomplete_publication_recovers_but_confirmed_missing_or_corrupt_bytes_keep_metadata() {
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let data = dir.path().join("data");
    protocol::ensure_private_dir(&data).unwrap();
    let db = data.join("hub.sqlite");
    let store = HubStore::open(&db).unwrap();
    let record = claimed_task(&store, "recovery").await;
    let bytes = payload();
    let path = confirmed_artifact_file(&store, &record, &root, "art_one", &bytes).await;
    let other = rusqlite::Connection::open(&db).unwrap();
    other
        .execute("UPDATE task_artifacts SET confirmed_at_ms=NULL", [])
        .unwrap();
    drop(other);
    let unowned = path.with_file_name("unowned");
    std::fs::write(&unowned, b"keep").unwrap();
    store
        .reconcile_artifacts(root.clone(), T0 + 1)
        .await
        .unwrap();
    let artifact = store
        .read_artifact(root.clone(), record.id.clone(), "art_one".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(download_bytes(artifact), bytes);
    for missing in [false, true] {
        if missing {
            std::fs::remove_file(&path).unwrap();
        } else {
            std::fs::write(&path, b"corrupt").unwrap();
        }
        store
            .reconcile_artifacts(root.clone(), T0 + 2)
            .await
            .unwrap();
        assert_eq!(
            store
                .get_task(record.id.clone())
                .await
                .unwrap()
                .deliverable
                .artifacts
                .len(),
            1
        );
        assert!(store
            .read_artifact(root.clone(), record.id.clone(), "art_one".into())
            .await
            .unwrap()
            .is_none());
        assert_eq!(std::fs::read(&unowned).unwrap(), b"keep");
    }
}

#[tokio::test]
async fn links_validate_are_bounded_and_only_the_claimant_writes() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "links").await;

    let invalid = LinkRegistrationRequest {
        title: None,
        url: "javascript:alert(1)".into(),
        source_round_number: None,
    };
    assert!(matches!(
        store
            .register_link(worker(), record.id.clone(), "lnk_x".into(), invalid, T0)
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    let long_title = LinkRegistrationRequest {
        title: Some("x".repeat(300)),
        url: "https://example.com".into(),
        source_round_number: None,
    };
    assert!(matches!(
        store
            .register_link(worker(), record.id.clone(), "lnk_x".into(), long_title, T0)
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    let request = LinkRegistrationRequest {
        title: Some("PR".into()),
        url: "https://example.com/pr/1".into(),
        source_round_number: None,
    };
    store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_one".into(),
            request.clone(),
            T0,
        )
        .await
        .unwrap();
    // Idempotent repeat, conflicting reuse, and the per-Task bound.
    store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_one".into(),
            request.clone(),
            T0,
        )
        .await
        .unwrap();
    let conflict = LinkRegistrationRequest {
        title: Some("Other".into()),
        url: "https://example.com/other".into(),
        source_round_number: None,
    };
    assert!(matches!(
        store
            .register_link(worker(), record.id.clone(), "lnk_one".into(), conflict, T0)
            .await,
        Err(StoreError::LinkConflict)
    ));
    for index in 1..MAX_LINKS_PER_TASK {
        store
            .register_link(
                worker(),
                record.id.clone(),
                format!("lnk_{index:02}"),
                LinkRegistrationRequest {
                    title: None,
                    url: format!("https://example.com/{index}"),
                    source_round_number: None,
                },
                T0,
            )
            .await
            .unwrap();
    }
    let over = store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_over".into(),
            LinkRegistrationRequest {
                title: None,
                url: "https://example.com/over".into(),
                source_round_number: None,
            },
            T0,
        )
        .await;
    assert!(
        matches!(over, Err(StoreError::LinkLimitExceeded)),
        "{over:?}"
    );

    let foreign = store
        .register_link(
            other(),
            record.id.clone(),
            "lnk_foreign".into(),
            LinkRegistrationRequest {
                title: None,
                url: "https://example.com".into(),
                source_round_number: None,
            },
            T0,
        )
        .await;
    assert!(
        matches!(foreign, Err(StoreError::Unauthorized)),
        "{foreign:?}"
    );

    store
        .delete_link(worker(), record.id.clone(), "lnk_one".into(), T0 + 1)
        .await
        .unwrap();
    let detail = store.get_task(record.id).await.unwrap();
    assert_eq!(detail.deliverable.links.len(), MAX_LINKS_PER_TASK - 1);
    assert!(detail
        .deliverable
        .links
        .iter()
        .all(|link| link.id != "lnk_one"));
}

/// Seed one confirmed Artifact for deletion tests and return its published path.
async fn confirmed_artifact_file(
    store: &HubStore,
    record: &TaskRecord,
    root: &std::path::Path,
    artifact_id: &str,
    bytes: &[u8],
) -> std::path::PathBuf {
    store
        .publish_artifact(
            root.to_path_buf(),
            worker(),
            record.id.clone(),
            artifact_id.into(),
            stage(root, "keep.txt", bytes),
            T0,
        )
        .await
        .unwrap();
    root.join(record.id.as_str()).join(artifact_id)
}

#[tokio::test]
async fn a_database_failure_before_commit_keeps_the_artifact_file() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    protocol::ensure_private_dir(&data).unwrap();
    let db = data.join("hub.sqlite");
    let root = root(&dir);
    let store = HubStore::open(&db).unwrap();
    let record = claimed_task(&store, "delete-db-failure").await;
    let bytes = payload();
    let published = confirmed_artifact_file(&store, &record, &root, "art_keep", &bytes).await;
    assert!(published.exists());

    // Inject a failure into the metadata transaction on a second connection.
    let other = rusqlite::Connection::open(&db).unwrap();
    other
        .execute_batch(
            "CREATE TRIGGER reject_artifact_delete BEFORE DELETE ON task_artifacts \
             BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
        )
        .unwrap();
    let failure = store
        .delete_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_keep".into(),
            T0 + 3,
        )
        .await;
    assert!(failure.is_err(), "the injected database failure propagates");
    assert!(
        published.exists(),
        "a failed metadata transaction never deletes the file"
    );
    assert_eq!(
        store
            .get_task(record.id)
            .await
            .unwrap()
            .deliverable
            .artifacts
            .len(),
        1,
        "the Artifact metadata is unchanged"
    );
    drop(other);
}

#[tokio::test]
#[cfg(unix)]
async fn a_filesystem_cleanup_failure_after_commit_never_restores_metadata() {
    use std::os::unix::fs::PermissionsExt;

    // Root can unlink inside a read-only directory; the failure cannot be produced there.
    // SAFETY: geteuid takes no arguments and only reads the process credential.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }

    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "delete-fs-failure").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    let published = confirmed_artifact_file(&store, &record, &root, "art_orphan", &bytes).await;
    let task_dir = root.join(record.id.as_str());
    std::fs::set_permissions(&task_dir, std::fs::Permissions::from_mode(0o500)).unwrap();

    let removed = store
        .delete_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_orphan".into(),
            T0 + 3,
        )
        .await;
    std::fs::set_permissions(&task_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert!(
        removed.is_ok(),
        "committed metadata deletion is not rolled back by filesystem cleanup"
    );
    assert!(
        published.exists(),
        "the undeletable file remains until reconciliation"
    );
    assert!(
        store
            .get_task(record.id.clone())
            .await
            .unwrap()
            .deliverable
            .artifacts
            .is_empty(),
        "the deleted metadata stays deleted"
    );

    store.reconcile_artifacts(root, T0 + 4).await.unwrap();
    assert!(
        !published.exists(),
        "startup reconciliation removes the unreferenced canonical file"
    );
}

#[tokio::test]
#[cfg(unix)]
async fn orphan_cleanup_after_failed_delete_allows_reusing_the_artifact_id() {
    use std::os::unix::fs::PermissionsExt;

    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "delete-orphan-reuse").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    let published = confirmed_artifact_file(&store, &record, &root, "art_reuse", &bytes).await;
    let task_dir = root.join(record.id.as_str());

    // A permissive directory makes the post-commit unlink fail its private-path guard even
    // when tests run as root, leaving a canonical file with no metadata row.
    std::fs::set_permissions(&task_dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    let removed = store
        .delete_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_reuse".into(),
            T0 + 3,
        )
        .await;
    std::fs::set_permissions(&task_dir, std::fs::Permissions::from_mode(0o700)).unwrap();

    assert!(removed.is_ok());
    assert!(published.exists(), "the failed unlink leaves an orphan");
    assert!(store
        .get_task(record.id.clone())
        .await
        .unwrap()
        .deliverable
        .artifacts
        .is_empty());

    let conflict = store
        .publish_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_reuse".into(),
            stage(&root, "reuse.txt", &bytes),
            T0 + 4,
        )
        .await;
    assert!(
        matches!(conflict, Err(StoreError::ArtifactConflict)),
        "the orphan blocks ID reuse before reconciliation: {conflict:?}"
    );

    store
        .reconcile_artifacts(root.clone(), T0 + 5)
        .await
        .unwrap();
    assert!(!published.exists(), "reconciliation removed the orphan");

    let (receipt, event) = store
        .publish_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_reuse".into(),
            stage(&root, "reuse.txt", &bytes),
            T0 + 6,
        )
        .await
        .unwrap();
    assert!(receipt.confirmed);
    assert!(event.is_some(), "reusing the ID publishes afresh");
    let artifact = store
        .read_artifact(root, record.id, "art_reuse".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(download_bytes(artifact), bytes);
}

#[tokio::test]
async fn orphan_reconciliation_keeps_referenced_files_and_removes_each_orphan() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "orphan-batch").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    let referenced = [
        confirmed_artifact_file(&store, &record, &root, "art_ref_one", &bytes).await,
        confirmed_artifact_file(&store, &record, &root, "art_ref_two", &bytes).await,
    ];
    let task_dir = root.join(record.id.as_str());
    let orphans = ["art_orphan_one", "art_orphan_two", "art_orphan_three"]
        .into_iter()
        .map(|artifact_id| {
            let path = task_dir.join(artifact_id);
            protocol::write_private_file_atomic(&path, b"orphan").unwrap();
            path
        })
        .collect::<Vec<_>>();

    store.reconcile_artifacts(root, T0 + 10).await.unwrap();

    for path in referenced {
        assert!(path.exists(), "referenced Artifact file must remain");
    }
    for path in orphans {
        assert!(!path.exists(), "unreferenced Artifact file must be removed");
    }
}

#[tokio::test]
async fn periodic_retention_reconciles_a_resident_interrupted_publication() {
    let dir = tempfile::tempdir().unwrap();
    let hub_dir = dir.path().join("hub");
    let db = hub_dir.join("hub.sqlite");
    let root = hub_dir.join("artifacts");
    let store = HubStore::open(&db).unwrap();
    let record = claimed_task(&store, "resident-recovery").await;
    let bytes = payload();
    let published = confirmed_artifact_file(&store, &record, &root, "art_resident", &bytes).await;

    let other = rusqlite::Connection::open(&db).unwrap();
    other
        .execute(
            "UPDATE task_artifacts SET confirmed_at_ms=NULL, created_at_ms=?1 \
             WHERE task_id=?2 AND artifact_id='art_resident'",
            rusqlite::params![T0, record.id.as_str()],
        )
        .unwrap();
    drop(other);

    let sweep = store
        .prune_retained(0, 0, root.clone(), 0, T0 + 10)
        .await
        .unwrap();
    assert_eq!(
        sweep.artifacts, 0,
        "the matching interrupted publication is confirmed before prune"
    );
    assert!(published.exists());
    let artifact = store
        .read_artifact(root, record.id.clone(), "art_resident".into())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(download_bytes(artifact), bytes);

    let other = rusqlite::Connection::open(&db).unwrap();
    let confirmed_at: Option<i64> = other
        .query_row(
            "SELECT confirmed_at_ms FROM task_artifacts \
             WHERE task_id=?1 AND artifact_id='art_resident'",
            [record.id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(confirmed_at, Some(T0 + 10));
}

/// Periodic retention reconciles matching files first, preserves every confirmed Artifact,
/// and prunes abandoned intents only once their age exceeds the upload retention cutoff.
#[tokio::test]
async fn periodic_retention_enforces_artifact_age_and_preserves_confirmed_rows() {
    const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

    let dir = tempfile::tempdir().unwrap();
    let hub_dir = dir.path().join("hub");
    let db = hub_dir.join("hub.sqlite");
    let root = hub_dir.join("artifacts");
    let store = HubStore::open(&db).unwrap();
    let record = claimed_task(&store, "artifact-retention-boundary").await;
    let now = T0 + 5 * DAY_MS;
    let cutoff = now - DAY_MS;
    let bytes = payload();

    let confirmed_path =
        confirmed_artifact_file(&store, &record, &root, "art_confirmed", &bytes).await;
    let reconciled_path =
        confirmed_artifact_file(&store, &record, &root, "art_reconciled", &bytes).await;

    let other = rusqlite::Connection::open(&db).unwrap();
    other
        .execute(
            "UPDATE task_artifacts SET created_at_ms=?1 WHERE artifact_id='art_confirmed'",
            rusqlite::params![cutoff - 1],
        )
        .unwrap();
    other
        .execute(
            "UPDATE task_artifacts SET created_at_ms=?1, confirmed_at_ms=NULL \
             WHERE artifact_id='art_reconciled'",
            rusqlite::params![cutoff - 1],
        )
        .unwrap();
    for (artifact_id, created_at_ms) in [
        ("art_older", cutoff - 1),
        ("art_boundary", cutoff),
        ("art_recent", cutoff + 1),
    ] {
        other
            .execute(
                "INSERT INTO task_artifacts \
                 (task_id, artifact_id, name, media_type, size_bytes, sha256, created_at_ms) \
                 VALUES (?1, ?2, 'abandoned.txt', 'text/plain', 0, ?3, ?4)",
                rusqlite::params![
                    record.id.as_str(),
                    artifact_id,
                    "0".repeat(64),
                    created_at_ms
                ],
            )
            .unwrap();
    }
    drop(other);

    let first = store
        .prune_retained(0, 0, root.clone(), DAY_MS, now)
        .await
        .unwrap();
    assert_eq!(
        first.artifacts, 1,
        "only the strictly older abandoned intent is pruned"
    );

    let artifact_state = |artifact_id: &str| -> Option<Option<i64>> {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.query_row(
            "SELECT confirmed_at_ms FROM task_artifacts \
             WHERE task_id=?1 AND artifact_id=?2",
            rusqlite::params![record.id.as_str(), artifact_id],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()
        .unwrap()
    };
    assert_eq!(artifact_state("art_confirmed"), Some(Some(T0)));
    assert_eq!(artifact_state("art_reconciled"), Some(Some(now)));
    assert_eq!(artifact_state("art_older"), None);
    assert_eq!(artifact_state("art_boundary"), Some(None));
    assert_eq!(artifact_state("art_recent"), Some(None));
    assert!(confirmed_path.exists());
    assert!(reconciled_path.exists());

    for artifact_id in ["art_confirmed", "art_reconciled"] {
        let artifact = store
            .read_artifact(root.clone(), record.id.clone(), artifact_id.into())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(download_bytes(artifact), bytes);
    }
    assert_eq!(
        store
            .get_task(record.id.clone())
            .await
            .unwrap()
            .deliverable
            .artifacts
            .len(),
        2
    );

    let second = store
        .prune_retained(0, 0, root, DAY_MS, now + 1)
        .await
        .unwrap();
    assert_eq!(
        second.artifacts, 1,
        "the exact-cutoff intent expires once its age exceeds retention"
    );
    assert_eq!(artifact_state("art_boundary"), None);
    assert_eq!(artifact_state("art_recent"), Some(None));
}

fn stage_with_round(
    root: &std::path::Path,
    name: &str,
    bytes: &[u8],
    source_round_number: Option<u32>,
) -> VerifiedArtifact {
    use std::io::Write;
    protocol::ensure_private_dir(root).unwrap();
    let mut file = tempfile::NamedTempFile::new_in(root).unwrap();
    file.write_all(bytes).unwrap();
    let mut meta = registration(name, bytes);
    meta.source_round_number = source_round_number;
    VerifiedArtifact::verify(file.into_temp_path(), meta).unwrap()
}

#[tokio::test]
async fn deliverable_provenance_is_per_object_and_survives_later_rounds() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let record = submit(
        &store,
        "deliverable-provenance",
        manual_definition("deliverable-provenance"),
    )
    .await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(worker(), record.id.clone(), begin_first(T0), T0)
        .await
        .unwrap();
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes_one = payload();
    let bytes_two = b"second round bytes\n".to_vec();

    store
        .record_result(
            worker(),
            record.id.clone(),
            result(1, Some("# Round 1")),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .publish_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_r1".into(),
            stage_with_round(&root, "first.txt", &bytes_one, Some(1)),
            T0 + 2,
        )
        .await
        .unwrap();
    store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_r1".into(),
            LinkRegistrationRequest {
                title: Some("Round one".into()),
                url: "https://example.com/one".into(),
                source_round_number: Some(1),
            },
            T0 + 3,
        )
        .await
        .unwrap();

    // Round 2 updates the current Task Result and adds its own Deliverable entries.
    store
        .report_lifecycle(
            worker(),
            record.id.clone(),
            settle_idle(2, 1, T0 + 4),
            T0 + 4,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker(),
            record.id.clone(),
            report(
                3,
                T0 + 5,
                protocol::LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("req-round-2".into()),
                },
            ),
            T0 + 5,
        )
        .await
        .unwrap();
    store
        .record_result(
            worker(),
            record.id.clone(),
            result(2, Some("# Round 2")),
            T0 + 6,
        )
        .await
        .unwrap();
    store
        .publish_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_r2".into(),
            stage_with_round(&root, "second.txt", &bytes_two, Some(2)),
            T0 + 7,
        )
        .await
        .unwrap();
    store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_r2".into(),
            LinkRegistrationRequest {
                title: Some("Round two".into()),
                url: "https://example.com/two".into(),
                source_round_number: Some(2),
            },
            T0 + 8,
        )
        .await
        .unwrap();

    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        detail
            .deliverable
            .result
            .as_ref()
            .map(|result| result.markdown.as_str()),
        Some("# Round 2"),
        "the Task-level current Deliverable remains"
    );
    let artifacts = &detail.deliverable.artifacts;
    assert_eq!(artifacts.len(), 2);
    assert_eq!(artifacts[0].id, "art_r1");
    assert_eq!(artifacts[0].source_round_number, Some(1));
    assert_eq!(artifacts[1].id, "art_r2");
    assert_eq!(artifacts[1].source_round_number, Some(2));
    let links = &detail.deliverable.links;
    assert_eq!(links.len(), 2);
    assert_eq!(links[0].id, "lnk_r1");
    assert_eq!(links[0].source_round_number, Some(1));
    assert_eq!(links[1].id, "lnk_r2");
    assert_eq!(links[1].source_round_number, Some(2));

    // The same object ID and metadata with the same provenance is an idempotent retry.
    assert!(store
        .publish_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_r1".into(),
            stage_with_round(&root, "first.txt", &bytes_one, Some(1)),
            T0 + 9,
        )
        .await
        .unwrap()
        .1
        .is_none());
    store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_r1".into(),
            LinkRegistrationRequest {
                title: Some("Round one".into()),
                url: "https://example.com/one".into(),
                source_round_number: Some(1),
            },
            T0 + 9,
        )
        .await
        .unwrap();

    // The same IDs with conflicting provenance are refused and keep the earlier source.
    assert!(matches!(
        store
            .publish_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                "art_r1".into(),
                stage_with_round(&root, "first.txt", &bytes_one, Some(2)),
                T0 + 10,
            )
            .await,
        Err(StoreError::ArtifactConflict)
    ));
    assert!(matches!(
        store
            .register_link(
                worker(),
                record.id.clone(),
                "lnk_r1".into(),
                LinkRegistrationRequest {
                    title: Some("Round one".into()),
                    url: "https://example.com/one".into(),
                    source_round_number: Some(2),
                },
                T0 + 10,
            )
            .await,
        Err(StoreError::LinkConflict)
    ));

    // A source Round that does not belong to this Task is rejected; absence stays valid.
    assert!(matches!(
        store
            .publish_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                "art_missing_round".into(),
                stage_with_round(&root, "missing.txt", b"missing", Some(99)),
                T0 + 11,
            )
            .await,
        Err(StoreError::SourceRoundNotFound)
    ));
    assert!(matches!(
        store
            .register_link(
                worker(),
                record.id.clone(),
                "lnk_missing_round".into(),
                LinkRegistrationRequest {
                    title: None,
                    url: "https://example.com/missing".into(),
                    source_round_number: Some(99),
                },
                T0 + 11,
            )
            .await,
        Err(StoreError::SourceRoundNotFound)
    ));
    store
        .publish_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_unknown".into(),
            stage_with_round(&root, "unknown.txt", b"unknown", None),
            T0 + 12,
        )
        .await
        .unwrap();
    store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_unknown".into(),
            LinkRegistrationRequest {
                title: None,
                url: "https://example.com/unknown".into(),
                source_round_number: None,
            },
            T0 + 12,
        )
        .await
        .unwrap();

    let detail = store.get_task(record.id.clone()).await.unwrap();
    let artifact = |id: &str| {
        detail
            .deliverable
            .artifacts
            .iter()
            .find(|artifact| artifact.id == id)
            .unwrap()
    };
    let link = |id: &str| {
        detail
            .deliverable
            .links
            .iter()
            .find(|link| link.id == id)
            .unwrap()
    };
    assert_eq!(artifact("art_r1").source_round_number, Some(1));
    assert_eq!(artifact("art_unknown").source_round_number, None);
    assert_eq!(link("lnk_r1").source_round_number, Some(1));
    assert_eq!(link("lnk_unknown").source_round_number, None);
}
