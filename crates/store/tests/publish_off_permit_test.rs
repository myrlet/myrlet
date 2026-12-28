//! Artifact and archive publication keep file I/O outside the single-writer permit.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use protocol::{sha256_hex, ArchiveMetadata};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::archive::gzip;
use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn artifact_and_archive_file_io_run_without_the_writer_permit() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "off-permit", definition("off permit")).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();

    // Artifact: hold inside the file-I/O phase until an ordinary store read completes.
    let artifact_root = tempfile::tempdir().unwrap();
    let root = artifact_root.path().join("artifacts");
    protocol::ensure_private_dir(&root).unwrap();
    let bytes = b"artifact bytes".to_vec();
    let meta = protocol::ArtifactRegistrationRequest {
        name: "a.txt".into(),
        media_type: Some("text/plain".into()),
        size_bytes: bytes.len() as u64,
        sha256: sha256_hex(&bytes),
        source_round_number: None,
    };
    let staged = {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new_in(&root).unwrap();
        file.write_all(&bytes).unwrap();
        store::deliverable::VerifiedArtifact::verify(file.into_temp_path(), meta).unwrap()
    };
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let entered = Arc::new(Mutex::new(Some(entered_tx)));
    let release_hook = release.clone();
    store::test_support::set_artifact_io_hook(Arc::new(move || {
        if let Some(tx) = entered.lock().unwrap().take() {
            let _ = tx.send(());
        }
        // Bound the wait so a regression fails fast instead of hanging the suite.
        let (lock, cvar) = &*release_hook;
        let guard = lock.lock().unwrap();
        let _ = cvar.wait_timeout_while(guard, Duration::from_secs(5), |done| !*done);
    }));
    let publisher = {
        let store = store.clone();
        let worker = worker.clone();
        let task_id = task_id.clone();
        tokio::spawn(async move {
            store
                .publish_artifact(root, worker, task_id, "art_io".into(), staged, T0 + 1)
                .await
        })
    };
    entered_rx.await.expect("artifact file-I/O phase entered");
    let read = tokio::time::timeout(Duration::from_secs(2), store.get_task(task_id.clone()))
        .await
        .expect("store read must not block behind artifact file I/O");
    assert!(read.is_ok(), "store read failed: {read:?}");
    {
        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let (receipt, _) = publisher.await.unwrap().unwrap();
    assert!(receipt.confirmed);

    // Archive: same deterministic check during its file-I/O phase.
    let raw = b"archive bytes".to_vec();
    let verified = store::archive::VerifiedArchive::verify(
        gzip(&raw),
        ArchiveMetadata {
            raw_length: raw.len() as u64,
            raw_sha256: sha256_hex(&raw),
        },
    )
    .unwrap();
    let (entered_tx, entered_rx) = tokio::sync::oneshot::channel();
    let release = Arc::new((Mutex::new(false), Condvar::new()));
    let entered = Arc::new(Mutex::new(Some(entered_tx)));
    let release_hook = release.clone();
    store::test_support::set_archive_io_hook(Arc::new(move || {
        if let Some(tx) = entered.lock().unwrap().take() {
            let _ = tx.send(());
        }
        let (lock, cvar) = &*release_hook;
        let guard = lock.lock().unwrap();
        let _ = cvar.wait_timeout_while(guard, Duration::from_secs(5), |done| !*done);
    }));
    let publisher = {
        let store = store.clone();
        let worker = worker.clone();
        let task_id = task_id.clone();
        tokio::spawn(async move {
            store
                .publish_archive(worker, task_id, verified, T0 + 2)
                .await
        })
    };
    entered_rx.await.expect("archive file-I/O phase entered");
    let read = tokio::time::timeout(Duration::from_secs(2), store.get_task(task_id.clone()))
        .await
        .expect("store read must not block behind archive file I/O");
    assert!(read.is_ok(), "store read failed: {read:?}");
    {
        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let (receipt, _) = publisher.await.unwrap().unwrap();
    assert!(receipt.confirmed);
}
