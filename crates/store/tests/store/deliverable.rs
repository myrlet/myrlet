//! Deliverable parts, Artifact upload/retry/integrity, restart recovery, retention, and Links.

use base64::Engine;
use myrlet_protocol::{
    ArtifactChunkRequest, ArtifactRegistrationRequest, LinkRegistrationRequest,
    ARTIFACT_UPLOAD_RETENTION_MS, MAX_ARTIFACTS_PER_TASK, MAX_ARTIFACT_BYTES,
    MAX_ARTIFACT_CHUNK_BYTES, MAX_ARTIFACT_TOTAL_BYTES, MAX_LINKS_PER_TASK,
};

use crate::support::*;

fn root(dir: &tempfile::TempDir) -> std::path::PathBuf {
    dir.path().join("artifacts")
}

fn payload() -> Vec<u8> {
    b"the exact artifact bytes\n".repeat(64)
}

fn registration(name: &str, bytes: &[u8]) -> ArtifactRegistrationRequest {
    ArtifactRegistrationRequest {
        name: name.to_string(),
        media_type: Some("text/plain".to_string()),
        size_bytes: bytes.len() as u64,
        sha256: myrlet_protocol::sha256_hex(bytes),
    }
}

fn chunk(offset: u64, bytes: &[u8]) -> ArtifactChunkRequest {
    ArtifactChunkRequest {
        offset,
        data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    }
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
                summary: Some("last assistant text".into()),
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
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_one".into(),
            registration("report.txt", &bytes),
            T0 + 3,
        )
        .await
        .unwrap();
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_one".into(),
            chunk(0, &bytes),
            T0 + 4,
        )
        .await
        .unwrap();
    store
        .finalize_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_one".into(),
            T0 + 5,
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
            },
            T0 + 6,
        )
        .await
        .unwrap();

    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(
        detail.deliverable.summary.as_deref(),
        Some("last assistant text")
    );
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
        TaskStatus::Dispatched,
        "Deliverable is not a verdict"
    );
    assert_eq!(
        detail
            .progress
            .as_ref()
            .map(|steps| steps[0].title.as_str()),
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
    assert!(detail.deliverable.summary.is_some());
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
    assert!(detail.deliverable.summary.is_some());
}

#[tokio::test]
async fn artifact_upload_is_retry_safe_and_downloadable() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "retry").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    let (first, second) = bytes.split_at(bytes.len() / 2);

    let (registered, _) = store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            registration("data.bin", &bytes),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(registered.received_bytes, 0);
    assert!(!registered.confirmed);

    let r1 = store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            chunk(0, first),
            T0 + 1,
        )
        .await
        .unwrap();
    assert_eq!(r1.received_bytes, first.len() as u64);

    // A replayed first chunk is idempotent.
    let replay = store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            chunk(0, first),
            T0 + 2,
        )
        .await
        .unwrap();
    assert_eq!(replay.received_bytes, first.len() as u64);

    // An overlapping chunk that matches accepted bytes extends the prefix.
    let overlap = [first, &second[..4]].concat();
    let r2 = store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            chunk(0, &overlap),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(r2.received_bytes, (first.len() + 4) as u64);

    // A chunk beyond the acknowledged prefix is a gap.
    let gap = store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            chunk(bytes.len() as u64, second),
            T0 + 4,
        )
        .await;
    assert!(matches!(gap, Err(StoreError::ArtifactOffsetGap)), "{gap:?}");

    // A conflicting overlap is rejected.
    let mut conflicting = first.to_vec();
    conflicting[0] ^= 0xff;
    let conflict = store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            chunk(0, &conflicting),
            T0 + 5,
        )
        .await;
    assert!(
        matches!(conflict, Err(StoreError::ArtifactConflict)),
        "{conflict:?}"
    );

    // Resume from the acknowledged prefix and finalize.
    let rest = &bytes[(first.len() + 4)..];
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            chunk(r2.received_bytes, rest),
            T0 + 6,
        )
        .await
        .unwrap();
    let (confirmed, _) = store
        .finalize_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            T0 + 7,
        )
        .await
        .unwrap();
    assert!(confirmed.confirmed);
    assert_eq!(confirmed.received_bytes, bytes.len() as u64);

    // Repeating finalization is idempotent.
    let (again, event) = store
        .finalize_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_retry".into(),
            T0 + 8,
        )
        .await
        .unwrap();
    assert!(again.confirmed);
    assert!(event.is_empty());

    let download = store
        .read_artifact(root, record.id.clone(), "art_retry".into())
        .await
        .unwrap()
        .expect("a confirmed Artifact downloads");
    assert_eq!(download.bytes, bytes);
    assert_eq!(download.name, "data.bin");
}

#[tokio::test]
async fn artifact_verification_failure_discards_receiving_bytes() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "verify").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let declared = payload();
    let mut different = declared.clone();
    different[0] ^= 0xff;
    assert_eq!(different.len(), declared.len());

    store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_bad".into(),
            registration("bad.bin", &declared),
            T0,
        )
        .await
        .unwrap();
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_bad".into(),
            chunk(0, &different),
            T0 + 1,
        )
        .await
        .unwrap();
    let failure = store
        .finalize_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_bad".into(),
            T0 + 2,
        )
        .await;
    assert!(
        matches!(failure, Err(StoreError::ArtifactVerificationFailed)),
        "{failure:?}"
    );

    // The receiving bytes were discarded, so a restart begins at offset zero.
    let (reset, _) = store
        .register_artifact(
            root,
            worker(),
            record.id.clone(),
            "art_bad".into(),
            registration("bad.bin", &declared),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(reset.received_bytes, 0);
    assert!(!reset.confirmed);
}

#[tokio::test]
async fn artifact_limits_validation_and_authorization() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "limits").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();

    let bad_name = ArtifactRegistrationRequest {
        name: "../escape".into(),
        ..registration("x", &bytes)
    };
    assert!(matches!(
        store
            .register_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                "art_x".into(),
                bad_name,
                T0
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    let bad_sha = ArtifactRegistrationRequest {
        sha256: "A".repeat(64),
        ..registration("x", &bytes)
    };
    assert!(matches!(
        store
            .register_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                "art_x".into(),
                bad_sha,
                T0
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    let too_large = ArtifactRegistrationRequest {
        size_bytes: MAX_ARTIFACT_BYTES + 1,
        ..registration("x", &bytes)
    };
    assert!(matches!(
        store
            .register_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                "art_x".into(),
                too_large,
                T0
            )
            .await,
        Err(StoreError::ArtifactTooLarge)
    ));
    assert!(matches!(
        store
            .register_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                "../x".into(),
                registration("x", &bytes),
                T0
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));

    // A chunk beyond the fixed chunk bound is invalid input.
    let oversized_chunk = ArtifactChunkRequest {
        offset: 0,
        data_base64: base64::engine::general_purpose::STANDARD.encode(vec![
            0u8;
            MAX_ARTIFACT_CHUNK_BYTES
                + 1
        ]),
    };
    assert!(matches!(
        store
            .record_artifact_chunk(
                root.clone(),
                worker(),
                record.id.clone(),
                "art_none".into(),
                oversized_chunk,
                T0
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));

    // The per-Task collection bound is enforced before a new row is inserted.
    for index in 0..MAX_ARTIFACTS_PER_TASK {
        store
            .register_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                format!("art_{index:02}"),
                ArtifactRegistrationRequest {
                    name: format!("file-{index}.txt"),
                    media_type: None,
                    size_bytes: 1,
                    sha256: myrlet_protocol::sha256_hex(b"x"),
                },
                T0,
            )
            .await
            .unwrap();
    }
    let over = store
        .register_artifact(
            root,
            worker(),
            record.id.clone(),
            "art_more".into(),
            registration("more.txt", b"x"),
            T0,
        )
        .await;
    assert!(
        matches!(over, Err(StoreError::ArtifactLimitExceeded)),
        "{over:?}"
    );

    // Only the claiming Worker may write.
    let foreign = store
        .register_artifact(
            std::path::PathBuf::from("/nonexistent"),
            other(),
            record.id.clone(),
            "art_foreign".into(),
            registration("x", b"x"),
            T0,
        )
        .await;
    assert!(
        matches!(foreign, Err(StoreError::Unauthorized)),
        "{foreign:?}"
    );
}

#[tokio::test]
async fn aggregate_artifact_bytes_are_bounded() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "aggregate").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let per_file = MAX_ARTIFACT_BYTES;
    assert_eq!(per_file * 4, MAX_ARTIFACT_TOTAL_BYTES);
    for index in 0..4 {
        store
            .register_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                format!("art_{index}"),
                ArtifactRegistrationRequest {
                    name: format!("big-{index}.bin"),
                    media_type: None,
                    size_bytes: per_file,
                    sha256: "a".repeat(64),
                },
                T0,
            )
            .await
            .unwrap();
    }
    let over = store
        .register_artifact(
            root,
            worker(),
            record.id.clone(),
            "art_over".into(),
            ArtifactRegistrationRequest {
                name: "one-more.bin".into(),
                media_type: None,
                size_bytes: 1,
                sha256: "a".repeat(64),
            },
            T0,
        )
        .await;
    assert!(
        matches!(over, Err(StoreError::ArtifactTooLarge)),
        "{over:?}"
    );
}

#[tokio::test]
async fn confirmed_artifacts_survive_restart_and_expiry() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    myrlet_protocol::ensure_private_dir(&data).unwrap();
    let db = data.join("hub.sqlite");
    let root = root(&dir);
    let store = HubStore::open(&db).unwrap();
    let record = claimed_task(&store, "survive").await;
    let bytes = payload();
    for id in ["art_keep", "art_expire"] {
        store
            .register_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                id.into(),
                registration("file.txt", &bytes),
                T0,
            )
            .await
            .unwrap();
        store
            .record_artifact_chunk(
                root.clone(),
                worker(),
                record.id.clone(),
                id.into(),
                chunk(0, &bytes),
                T0 + 1,
            )
            .await
            .unwrap();
        if id == "art_keep" {
            store
                .finalize_artifact(root.clone(), worker(), record.id.clone(), id.into(), T0 + 2)
                .await
                .unwrap();
        }
    }
    drop(store);

    let store = HubStore::open(&db).unwrap();
    store
        .reconcile_artifacts(root.clone(), T0 + 3)
        .await
        .unwrap();
    let kept = store
        .read_artifact(root.clone(), record.id.clone(), "art_keep".into())
        .await
        .unwrap();
    assert_eq!(kept.expect("confirmed artifact persists").bytes, bytes);

    // The abandoned unconfirmed upload expires; the confirmed one does not.
    let later = T0 + ARTIFACT_UPLOAD_RETENTION_MS + 10;
    let sweep = store
        .prune_retained(
            10_000,
            0,
            0,
            root.clone(),
            ARTIFACT_UPLOAD_RETENTION_MS,
            later,
        )
        .await
        .unwrap();
    assert_eq!(sweep.artifacts, 1);
    assert!(store
        .read_artifact(root.clone(), record.id.clone(), "art_expire".into())
        .await
        .unwrap()
        .is_none());
    assert!(store
        .read_artifact(root, record.id, "art_keep".into())
        .await
        .unwrap()
        .is_some());
}

#[tokio::test]
async fn restart_resumes_an_interrupted_upload() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    myrlet_protocol::ensure_private_dir(&data).unwrap();
    let db = data.join("hub.sqlite");
    let root = root(&dir);
    let bytes = payload();
    let (first, rest) = bytes.split_at(bytes.len() / 2);

    let store = HubStore::open(&db).unwrap();
    let record = claimed_task(&store, "resume").await;
    store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_resume".into(),
            registration("data.bin", &bytes),
            T0,
        )
        .await
        .unwrap();
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_resume".into(),
            chunk(0, first),
            T0 + 1,
        )
        .await
        .unwrap();
    drop(store);

    let store = HubStore::open(&db).unwrap();
    store
        .reconcile_artifacts(root.clone(), T0 + 2)
        .await
        .unwrap();
    let (receipt, _) = store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_resume".into(),
            registration("data.bin", &bytes),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(receipt.received_bytes, first.len() as u64);
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_resume".into(),
            chunk(receipt.received_bytes, rest),
            T0 + 4,
        )
        .await
        .unwrap();
    store
        .finalize_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_resume".into(),
            T0 + 5,
        )
        .await
        .unwrap();
    let download = store
        .read_artifact(root, record.id, "art_resume".into())
        .await
        .unwrap()
        .expect("resumed and confirmed");
    assert_eq!(download.bytes, bytes);
}

#[tokio::test]
async fn restart_recovers_an_interrupted_finalization_and_removes_orphans() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    myrlet_protocol::ensure_private_dir(&data).unwrap();
    let db = data.join("hub.sqlite");
    let root = root(&dir);
    let bytes = payload();

    let store = HubStore::open(&db).unwrap();
    let record = claimed_task(&store, "finalize-crash").await;
    store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_crash".into(),
            registration("data.bin", &bytes),
            T0,
        )
        .await
        .unwrap();
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_crash".into(),
            chunk(0, &bytes),
            T0 + 1,
        )
        .await
        .unwrap();
    let task_dir = root.join(record.id.as_str());
    // Simulate a crash after the verified rename but before the SQLite confirmation.
    std::fs::rename(
        task_dir.join(".receiving-art_crash"),
        task_dir.join("art_crash"),
    )
    .unwrap();
    std::fs::write(task_dir.join("orphan.tmp"), b"orphan").unwrap();
    drop(store);

    let store = HubStore::open(&db).unwrap();
    store
        .reconcile_artifacts(root.clone(), T0 + 2)
        .await
        .unwrap();
    assert!(!task_dir.join("orphan.tmp").exists(), "orphan removed");
    let download = store
        .read_artifact(root, record.id.clone(), "art_crash".into())
        .await
        .unwrap()
        .expect("the verified published file is confirmed");
    assert_eq!(download.bytes, bytes);
    let detail = store.get_task(record.id).await.unwrap();
    assert_eq!(detail.deliverable.artifacts.len(), 1);
}

#[tokio::test]
async fn deleting_one_artifact_leaves_another_and_the_other_parts_untouched() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "delete").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    for id in ["art_a", "art_b"] {
        store
            .register_artifact(
                root.clone(),
                worker(),
                record.id.clone(),
                id.into(),
                registration("x.txt", &bytes),
                T0,
            )
            .await
            .unwrap();
        store
            .record_artifact_chunk(
                root.clone(),
                worker(),
                record.id.clone(),
                id.into(),
                chunk(0, &bytes),
                T0 + 1,
            )
            .await
            .unwrap();
        store
            .finalize_artifact(root.clone(), worker(), record.id.clone(), id.into(), T0 + 2)
            .await
            .unwrap();
    }
    store
        .register_link(
            worker(),
            record.id.clone(),
            "lnk_a".into(),
            LinkRegistrationRequest {
                title: None,
                url: "https://example.com".into(),
            },
            T0,
        )
        .await
        .unwrap();

    store
        .delete_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_a".into(),
            T0 + 3,
        )
        .await
        .unwrap();
    assert!(!root.join(record.id.as_str()).join("art_a").exists());
    let detail = store.get_task(record.id.clone()).await.unwrap();
    assert_eq!(detail.deliverable.artifacts.len(), 1);
    assert_eq!(detail.deliverable.artifacts[0].id, "art_b");
    assert_eq!(detail.deliverable.links.len(), 1);
    assert!(store
        .read_artifact(root, record.id, "art_a".into())
        .await
        .unwrap()
        .is_none());
}

#[tokio::test]
async fn links_validate_are_bounded_and_only_the_claimant_writes() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "links").await;

    let invalid = LinkRegistrationRequest {
        title: None,
        url: "javascript:alert(1)".into(),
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

#[tokio::test]
async fn zero_byte_artifact_finalizes_and_downloads_empty_bytes() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "zero-byte").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let empty = b"";
    let expected_sha = myrlet_protocol::sha256_hex(empty);

    let (registered, _) = store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_empty".into(),
            registration("empty.txt", empty),
            T0,
        )
        .await
        .unwrap();
    assert_eq!(registered.received_bytes, 0);
    assert!(!registered.confirmed);

    // No chunk is sent for an empty file; finalization still verifies it.
    let (confirmed, _) = store
        .finalize_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_empty".into(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(confirmed.confirmed);
    assert_eq!(confirmed.received_bytes, 0);

    let detail = store.get_task(record.id.clone()).await.unwrap();
    let artifact = &detail.deliverable.artifacts[0];
    assert_eq!(artifact.name, "empty.txt");
    assert_eq!(artifact.size_bytes, 0);
    assert_eq!(artifact.sha256, expected_sha);

    let download = store
        .read_artifact(root, record.id, "art_empty".into())
        .await
        .unwrap()
        .expect("an empty confirmed Artifact downloads");
    assert_eq!(download.size_bytes, 0);
    assert_eq!(download.sha256, expected_sha);
    assert!(download.bytes.is_empty());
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
        .register_artifact(
            root.to_path_buf(),
            worker(),
            record.id.clone(),
            artifact_id.into(),
            registration("keep.txt", bytes),
            T0,
        )
        .await
        .unwrap();
    store
        .record_artifact_chunk(
            root.to_path_buf(),
            worker(),
            record.id.clone(),
            artifact_id.into(),
            chunk(0, bytes),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .finalize_artifact(
            root.to_path_buf(),
            worker(),
            record.id.clone(),
            artifact_id.into(),
            T0 + 2,
        )
        .await
        .unwrap();
    root.join(record.id.as_str()).join(artifact_id)
}

#[tokio::test]
async fn a_database_failure_before_commit_keeps_the_artifact_file() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    myrlet_protocol::ensure_private_dir(&data).unwrap();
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
        "startup reconciliation removes the orphan file"
    );
}

/// A Task directory replaced by a symlink is never entered: reconciliation must neither
/// open its files nor delete anything through the link.
#[tokio::test]
#[cfg(unix)]
async fn restart_never_traverses_a_symlinked_task_artifact_directory() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "symlink-task-dir").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_linked".into(),
            registration("data.bin", &bytes),
            T0,
        )
        .await
        .unwrap();
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_linked".into(),
            chunk(0, &bytes[..bytes.len() / 2]),
            T0 + 1,
        )
        .await
        .unwrap();

    let task_dir = root.join(record.id.as_str());
    std::fs::remove_dir_all(&task_dir).unwrap();
    let outside = dir.path().join("outside");
    std::fs::create_dir(&outside).unwrap();
    std::fs::write(outside.join("keep.txt"), b"keep").unwrap();
    std::os::unix::fs::symlink(&outside, &task_dir).unwrap();

    store.reconcile_artifacts(root, T0 + 2).await.unwrap();

    assert_eq!(
        std::fs::read(outside.join("keep.txt")).unwrap(),
        b"keep",
        "no file is read or removed through the Task-directory symlink"
    );
    assert!(
        std::fs::symlink_metadata(&task_dir).unwrap().is_symlink(),
        "the link itself is left for the operator"
    );
}

/// A receiving path replaced by a symlink is never opened or truncated: the link is
/// unlinked and the acknowledged prefix is reset.
#[tokio::test]
#[cfg(unix)]
async fn restart_unlinks_a_symlinked_receiving_file_and_resets_its_prefix() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "symlink-receiving").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    let first = &bytes[..bytes.len() / 2];
    store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_link".into(),
            registration("data.bin", &bytes),
            T0,
        )
        .await
        .unwrap();
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_link".into(),
            chunk(0, first),
            T0 + 1,
        )
        .await
        .unwrap();

    let temp = root.join(record.id.as_str()).join(".receiving-art_link");
    std::fs::remove_file(&temp).unwrap();
    let victim = dir.path().join("victim.bin");
    let victim_bytes = vec![b'v'; 4096];
    std::fs::write(&victim, &victim_bytes).unwrap();
    std::os::unix::fs::symlink(&victim, &temp).unwrap();

    store
        .reconcile_artifacts(root.clone(), T0 + 2)
        .await
        .unwrap();

    assert_eq!(
        std::fs::read(&victim).unwrap(),
        victim_bytes,
        "the link target is never opened or truncated"
    );
    assert!(
        std::fs::symlink_metadata(&temp).is_err(),
        "the receiving symlink itself is unlinked"
    );
    let (receipt, _) = store
        .register_artifact(
            root,
            worker(),
            record.id,
            "art_link".into(),
            registration("data.bin", &bytes),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(receipt.received_bytes, 0, "the prefix is reset");
}

/// A group-accessible Task directory is refused: it is not traversed or re-moded, so its
/// receiving bytes and unreferenced files stay untouched.
#[tokio::test]
#[cfg(unix)]
async fn restart_refuses_a_permissive_task_artifact_directory() {
    use std::os::unix::fs::PermissionsExt;

    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "permissive-task-dir").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    let first = &bytes[..bytes.len() / 2];
    store
        .register_artifact(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_perm".into(),
            registration("data.bin", &bytes),
            T0,
        )
        .await
        .unwrap();
    store
        .record_artifact_chunk(
            root.clone(),
            worker(),
            record.id.clone(),
            "art_perm".into(),
            chunk(0, first),
            T0 + 1,
        )
        .await
        .unwrap();

    let task_dir = root.join(record.id.as_str());
    let temp = task_dir.join(".receiving-art_perm");
    let orphan = task_dir.join("orphan.tmp");
    std::fs::write(&orphan, b"orphan").unwrap();
    std::fs::set_permissions(&task_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    store
        .reconcile_artifacts(root.clone(), T0 + 2)
        .await
        .unwrap();

    assert_eq!(
        std::fs::metadata(&task_dir).unwrap().permissions().mode() & 0o777,
        0o755,
        "the directory is refused, never chmod-ed"
    );
    assert_eq!(
        std::fs::metadata(&temp).unwrap().len(),
        first.len() as u64,
        "the receiving file is left untouched"
    );
    assert_eq!(
        std::fs::read(&orphan).unwrap(),
        b"orphan",
        "an unreferenced file inside a refused directory is not removed"
    );

    std::fs::set_permissions(&task_dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    let (receipt, _) = store
        .register_artifact(
            root,
            worker(),
            record.id,
            "art_perm".into(),
            registration("data.bin", &bytes),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(receipt.received_bytes, first.len() as u64);
}

/// A published path replaced by a symlink is unlinked without following it; the row is
/// removed because the verified published file is gone.
#[tokio::test]
#[cfg(unix)]
async fn restart_unlinks_a_symlinked_published_file_without_following_it() {
    let store = HubStore::open_in_memory().unwrap();
    let record = claimed_task(&store, "symlink-published").await;
    let dir = tempfile::tempdir().unwrap();
    let root = root(&dir);
    let bytes = payload();
    let published = confirmed_artifact_file(&store, &record, &root, "art_published", &bytes).await;

    std::fs::remove_file(&published).unwrap();
    let victim_dir = dir.path().join("victim-dir");
    std::fs::create_dir(&victim_dir).unwrap();
    std::os::unix::fs::symlink(&victim_dir, &published).unwrap();

    store
        .reconcile_artifacts(root, T0 + 3)
        .await
        .expect("a non-regular published entry is refused, not opened");

    assert!(
        std::fs::symlink_metadata(&published).is_err(),
        "the published symlink itself is unlinked"
    );
    assert!(victim_dir.is_dir(), "the link target is untouched");
    assert!(
        store
            .get_task(record.id)
            .await
            .unwrap()
            .deliverable
            .artifacts
            .is_empty(),
        "the unverifiable row is removed"
    );
}
