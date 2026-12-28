//! Concurrent first-time archive publication must not clobber the confirmed archive file.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use protocol::{sha256_hex, ArchiveMetadata};
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::archive::gzip;
use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

fn verified(raw: &[u8], compressed: Vec<u8>) -> store::archive::VerifiedArchive {
    store::archive::VerifiedArchive::verify(
        compressed,
        ArchiveMetadata {
            raw_length: raw.len() as u64,
            raw_sha256: sha256_hex(raw),
        },
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_first_time_publish_keeps_the_winner_archive_intact() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "archive-conflict", definition("archive conflict")).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();

    let blocked_raw = b"blocked publisher bytes".to_vec();
    let winning_raw = b"winning archive bytes".to_vec();
    let winning_compressed = gzip(&winning_raw);
    let blocked = verified(&blocked_raw, gzip(&blocked_raw));
    let winning = verified(&winning_raw, winning_compressed.clone());

    // Hold the first publisher inside its file-I/O phase before it installs anything.
    // The second publisher then completes a full first-time publication, and only after
    // that does the first publisher attempt its no-clobber install and confirmation.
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
    let first = {
        let store = store.clone();
        let worker = worker.clone();
        let task_id = task_id.clone();
        tokio::spawn(async move {
            store
                .publish_archive(worker, task_id, blocked, T0 + 1)
                .await
        })
    };
    entered_rx
        .await
        .expect("first publisher entered file-I/O phase");

    let (_, event) = store
        .publish_archive(worker.clone(), task_id.clone(), winning, T0 + 2)
        .await
        .expect("second publisher completes first");
    assert!(event.is_some(), "first confirmation emits archive event");

    {
        let (lock, cvar) = &*release;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let blocked_error = first
        .await
        .unwrap()
        .expect_err("blocked publisher must conflict");
    assert!(
        matches!(blocked_error, StoreError::ArchiveConflict),
        "unexpected blocked publisher error: {blocked_error:?}"
    );
    let canonical = store
        .archives_root()
        .join(format!("{}.gz", task_id.as_str()));
    assert_eq!(std::fs::read(&canonical).unwrap(), winning_compressed);

    let archive = store
        .open_archive(task_id.clone())
        .await
        .unwrap()
        .expect("winning confirmed archive still verifies");
    drop(archive);
    let download = store
        .read_archive(task_id)
        .await
        .unwrap()
        .expect("confirmed archive downloads");
    assert_eq!(download.bytes, winning_raw);
    assert_eq!(download.raw_sha256, sha256_hex(&winning_raw));
}
