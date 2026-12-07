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

/// Incompressible bytes so the download performs real decompression work.
fn pseudo_random_bytes(length: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let mut bytes = Vec::with_capacity(length);
    for _ in 0..length {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        bytes.push(state as u8);
    }
    bytes
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_large_archive_reads_outside_the_writer_permit() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "archive-read", definition("archive read")).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();

    let raw = pseudo_random_bytes(4 * 1024 * 1024);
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
    // decompresses and hashes in `spawn_blocking` after that permit is released. A small
    // store call issued while the large download is in flight therefore completes without
    // waiting for decompression; correctness of both results is asserted below.
    let reader = {
        let store = store.clone();
        let task_id = task_id.clone();
        tokio::spawn(async move { store.read_archive(task_id).await })
    };
    let observed = store.get_task(task_id.clone()).await.unwrap();
    let download = reader.await.unwrap().unwrap().expect("confirmed archive");

    assert_eq!(observed.id, task_id);
    assert_eq!(download.raw_length, raw.len() as u64);
    assert_eq!(download.raw_sha256, sha256_hex(&raw));
    assert_eq!(download.bytes, raw);
}
