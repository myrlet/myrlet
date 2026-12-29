//! Disk-backed Task archives: private atomic files and retention.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use protocol::{sha256_hex, ArchiveMetadata, TaskId};
use rusqlite::Connection;
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::archive::gzip;
use common::task::{claim, definition, submit};
use common::worker::enrolled;
use common::T0;

fn pseudo_random(len: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_u32;
    let mut out = Vec::with_capacity(len);
    for _ in 0..len {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        out.push(state as u8);
    }
    out
}

fn file_store() -> (tempfile::TempDir, std::path::PathBuf, HubStore) {
    let dir = tempfile::tempdir().unwrap();
    let db = dir.path().join("hub/hub.sqlite");
    let store = HubStore::open(&db).unwrap();
    (dir, db, store)
}

fn mode_of(path: &Path) -> u32 {
    std::fs::metadata(path).unwrap().permissions().mode() & 0o777
}

async fn publish(
    store: &HubStore,
    worker: &protocol::WorkerId,
    task_id: &TaskId,
    raw: &[u8],
    now: i64,
) {
    publish_compressed(store, worker, task_id, raw, gzip(raw), now).await;
}

fn gzip_stored(bytes: &[u8]) -> Vec<u8> {
    use std::io::Write;
    let mut encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::none());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

async fn publish_compressed(
    store: &HubStore,
    worker: &protocol::WorkerId,
    task_id: &TaskId,
    raw: &[u8],
    compressed: Vec<u8>,
    now: i64,
) {
    let verified = store::archive::VerifiedArchive::verify(
        compressed,
        ArchiveMetadata {
            raw_length: raw.len() as u64,
            raw_sha256: sha256_hex(raw),
        },
    )
    .unwrap();
    store
        .publish_archive(worker.clone(), task_id.clone(), verified, now)
        .await
        .unwrap();
}

/// A 10 MB compressed archive lives in hub/archives as a 0600 file; SQLite stores only
/// bounded metadata, so the database growth stays well below 64 KiB.
#[tokio::test]
async fn a_ten_megabyte_archive_stays_in_a_private_file_and_barely_grows_sqlite() {
    let (_dir, db, store) = file_store();
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "disk-archive", definition("disk archive")).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let before = std::fs::metadata(&db).unwrap().len();

    let raw = pseudo_random(10 * 1024 * 1024);
    let compressed_len = gzip(&raw).len() as u64;
    assert!(compressed_len > 9 * 1024 * 1024);
    publish(&store, &worker, &task_id, &raw, T0 + 2).await;

    let archive = store
        .archives_root()
        .join(format!("{}.gz", task_id.as_str()));
    assert_eq!(std::fs::metadata(&archive).unwrap().len(), compressed_len);
    assert_eq!(mode_of(&archive), 0o600);
    let after = std::fs::metadata(&db).unwrap().len();
    assert!(
        after.saturating_sub(before) < 64 * 1024,
        "SQLite grew by {} bytes",
        after.saturating_sub(before)
    );

    let conn = Connection::open(&db).unwrap();
    let columns: Vec<String> = conn
        .prepare("SELECT name FROM pragma_table_info('task_archives') ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert!(
        !columns.iter().any(|column| column == "data"),
        "{columns:?}"
    );
    for expected in [
        "storage_path",
        "compressed_length",
        "raw_length",
        "raw_sha256",
        "confirmed_at_ms",
        "updated_at_ms",
        "pruned_at_ms",
    ] {
        assert!(
            columns.iter().any(|column| column == expected),
            "{expected}"
        );
    }
    let (storage_path, compressed_length): (String, i64) = conn
        .query_row(
            "SELECT storage_path, compressed_length FROM task_archives WHERE task_id=?1",
            [task_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(storage_path, format!("{}.gz", task_id.as_str()));
    assert_eq!(compressed_length as u64, compressed_len);

    let download = store.read_archive(task_id).await.unwrap().unwrap();
    assert_eq!(download.bytes, raw);
}

/// Configured retention removes only expired archive bytes, keeps the metadata audit row,
/// and makes the pruned archive unavailable.
#[tokio::test]
async fn archive_retention_deletes_the_file_but_keeps_metadata_and_audit_stamp() {
    let (_dir, db, store) = file_store();
    let (worker, _credential) = enrolled(&store).await;
    let old = submit(&store, "old-archive", definition("old archive")).await;
    let recent = submit(&store, "recent-archive", definition("recent archive")).await;
    store
        .claim_task(worker.clone(), claim(&old), T0)
        .await
        .unwrap();

    publish(&store, &worker, &old, b"old bytes", T0 + 2).await;
    let (worker2, _) = common::worker::pair_as(&store, common::worker::OTHER).await;
    common::worker::connect(&store, &worker2, &[]).await;
    store
        .claim_task(worker2.clone(), claim(&recent), T0 + 100)
        .await
        .unwrap();
    publish(&store, &worker2, &recent, b"recent bytes", T0 + 6_000).await;

    let root = store.archives_root().to_path_buf();
    let sweeps = store
        .prune_archives(root.clone(), 5_000, T0 + 10_000)
        .await
        .unwrap();
    assert_eq!(sweeps, 1);

    let old_path = root.join(format!("{}.gz", old.as_str()));
    assert!(!old_path.exists(), "the expired file is deleted");
    assert!(store.read_archive(old.clone()).await.unwrap().is_none());
    let conn = Connection::open(&db).unwrap();
    let (pruned_at, path): (Option<i64>, String) = conn
        .query_row(
            "SELECT pruned_at_ms, storage_path FROM task_archives WHERE task_id=?1",
            [old.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(pruned_at, Some(T0 + 10_000));
    assert_eq!(path, format!("{}.gz", old.as_str()));

    let recent_path = root.join(format!("{}.gz", recent.as_str()));
    assert!(recent_path.exists(), "the recent archive is retained");
    let download = store.read_archive(recent).await.unwrap().unwrap();
    assert_eq!(download.bytes, b"recent bytes");
}

#[tokio::test]
async fn exclusive_startup_removes_unreferenced_archives_and_keeps_confirmed_rows() {
    let (_dir, db, store) = file_store();
    let (worker, _credential) = enrolled(&store).await;
    let confirmed = submit(&store, "confirmed-archive", definition("confirmed archive")).await;
    store
        .claim_task(worker.clone(), claim(&confirmed), T0)
        .await
        .unwrap();
    publish(&store, &worker, &confirmed, b"confirmed bytes", T0 + 2).await;
    let root = store.archives_root().to_path_buf();
    let confirmed_path = root.join(format!("{}.gz", confirmed.as_str()));
    drop(store);

    let orphan = TaskId::new("CCCCCCCCCCCCCCCC").unwrap();
    let orphan_path = root.join(format!("{}.gz", orphan.as_str()));
    protocol::write_private_file_atomic(&orphan_path, &gzip(b"orphan bytes")).unwrap();
    let unowned_name = root.join("not-a-task.gz");
    protocol::write_private_file_atomic(&unowned_name, &gzip(b"unowned")).unwrap();

    let reopened = HubStore::open(&db).unwrap();
    assert!(
        !orphan_path.exists(),
        "exclusive startup removes an unreferenced canonical archive"
    );
    assert!(
        confirmed_path.exists(),
        "a confirmed archive with metadata is retained"
    );
    assert!(
        unowned_name.exists(),
        "non-canonical names are outside reconciliation scope"
    );
    let download = reopened.read_archive(confirmed).await.unwrap().unwrap();
    assert_eq!(download.bytes, b"confirmed bytes");
}

/// Re-uploading identical content repairs a same-length canonical archive file whose gzip
/// stream is corrupt or whose decompressed bytes no longer match the confirmed metadata.
#[tokio::test]
async fn publish_repairs_same_length_corruption() {
    let (_dir, _db, store) = file_store();
    let (worker, _credential) = enrolled(&store).await;
    let task_id = submit(&store, "archive-repair", definition("archive repair")).await;
    store
        .claim_task(worker.clone(), claim(&task_id), T0)
        .await
        .unwrap();

    let raw = b"the confirmed archive bytes ".repeat(32);
    let other = b"the different archive bytes ".repeat(32);
    let valid = gzip_stored(&raw);
    let same_length_other = gzip_stored(&other);
    assert_eq!(
        valid.len(),
        same_length_other.len(),
        "both streams have the same compressed length"
    );
    publish_compressed(&store, &worker, &task_id, &raw, valid.clone(), T0 + 2).await;

    let path = store
        .archives_root()
        .join(format!("{}.gz", task_id.as_str()));
    assert_eq!(std::fs::metadata(&path).unwrap().len(), valid.len() as u64);

    // A valid gzip stream of the same length that inflates to different bytes passes the
    // old length-only health check, but fails decompressed SHA-256 verification.
    std::fs::write(&path, &same_length_other).unwrap();
    publish_compressed(&store, &worker, &task_id, &raw, valid.clone(), T0 + 3).await;
    assert_eq!(std::fs::read(&path).unwrap(), valid);

    // Corrupting the compressed stream in place without changing its length also repairs.
    let mut corrupt = valid.clone();
    let middle = corrupt.len() / 2;
    corrupt[middle] ^= 0xff;
    std::fs::write(&path, &corrupt).unwrap();
    publish_compressed(&store, &worker, &task_id, &raw, valid.clone(), T0 + 4).await;
    assert_eq!(std::fs::read(&path).unwrap(), valid);

    let download = store.read_archive(task_id).await.unwrap().unwrap();
    assert_eq!(download.bytes, raw);
    assert_eq!(download.raw_sha256, sha256_hex(&raw));
}
