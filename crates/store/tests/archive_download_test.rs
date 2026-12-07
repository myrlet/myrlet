//! Archive downloads: a large confirmed archive round-trips through the async facade, and
//! decompression does not hold the single-writer permit.

use std::io::Write;
use std::sync::Arc;

use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use myrlet_protocol::{
    sha256_hex, ArchiveChunkRequest, ArchiveFinalizeRequest, MAX_ARCHIVE_CHUNK_BYTES,
};
use myrlet_store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

/// Incompressible bytes would exceed the 32 MiB compressed bound at this length; a
/// highly compressible stream keeps the test inside the protocol limit.

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_archive_reads_outside_the_writer_permit() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "archive-read", definition("archive read")).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();

    // A 32 MiB output (highly compressible, so it stays inside the 32 MiB compressed
    // bound) makes decompression take long enough for the concurrent read below to be
    // observable, instead of merely asserting that both calls eventually succeed.
    let raw = vec![0u8; 32 * 1024 * 1024];
    let compressed = gzip(&raw);
    let mut offset = 0u64;
    for chunk in compressed.chunks(MAX_ARCHIVE_CHUNK_BYTES) {
        let request = ArchiveChunkRequest {
            offset,
            data_base64: base64::engine::general_purpose::STANDARD.encode(chunk),
        };
        store
            .record_archive_chunk(worker.clone(), task_id.clone(), request, T0 + 1)
            .await
            .unwrap();
        offset += chunk.len() as u64;
    }
    store
        .finalize_archive(
            worker.clone(),
            task_id.clone(),
            ArchiveFinalizeRequest {
                raw_length: raw.len() as u64,
                raw_sha256: sha256_hex(&raw),
            },
            T0 + 2,
        )
        .await
        .unwrap();

    // The archive facade loads the compressed prefix under one brief `db.call` and then
    // decompresses and hashes in `spawn_blocking` after that permit is released. While
    // that large decompression runs, an ordinary store read must complete; if the read
    // regressed into one `db.call` it would block on the writer permit until the download
    // finished and this loop would observe no concurrent success.
    let reader = {
        let store = store.clone();
        let task_id = task_id.clone();
        tokio::spawn(async move { store.read_archive(task_id).await })
    };
    // Let the reader reach the decompression phase (it acquires the permit within
    // microseconds; the 32 MiB inflate takes far longer than this pause).
    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    let mut observed_while_reading = false;
    while !reader.is_finished() {
        match tokio::time::timeout(
            std::time::Duration::from_millis(50),
            store.get_task(task_id.clone()),
        )
        .await
        {
            Ok(Ok(_)) => {
                observed_while_reading = true;
                break;
            }
            Ok(Err(error)) => panic!("concurrent store read failed: {error}"),
            Err(_) => continue,
        }
    }
    let download = reader.await.unwrap().unwrap().expect("confirmed archive");

    assert!(
        observed_while_reading,
        "a store read must complete while the archive decompresses outside the writer permit"
    );
    assert_eq!(download.raw_length, raw.len() as u64);
    assert_eq!(download.raw_sha256, sha256_hex(&raw));
    assert_eq!(download.bytes, raw);
}
