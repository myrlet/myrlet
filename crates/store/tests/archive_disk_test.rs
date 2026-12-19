//! Disk-backed Task archives: private atomic files, legacy BLOB cutover, and retention.

use std::io::Write;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{sha256_hex, ArchiveMetadata, TaskId};
use rusqlite::Connection;
use store::HubStore;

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
    let compressed = gzip(raw);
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

/// A legacy BLOB row is cut over to a private disk file on first open, and the old data
/// column is removed. Reopening an already migrated database is idempotent.
#[tokio::test]
async fn legacy_blob_archives_cut_over_to_disk_and_reopen_idempotently() {
    let dir = tempfile::tempdir().unwrap();
    let hub = dir.path().join("hub");
    std::fs::create_dir(&hub).unwrap();
    std::fs::set_permissions(&hub, std::fs::Permissions::from_mode(0o700)).unwrap();
    let db = hub.join("hub.sqlite");
    let raw = b"legacy raw\nsecond line";
    let compressed = gzip(raw);
    let task_id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    {
        let conn = Connection::open(&db).unwrap();
        conn.execute_batch(
            "CREATE TABLE tasks (id TEXT PRIMARY KEY NOT NULL); \
             CREATE TABLE task_archives ( \
                 task_id TEXT PRIMARY KEY NOT NULL REFERENCES tasks(id) ON DELETE CASCADE, \
                 data BLOB NOT NULL, \
                 raw_length INTEGER NOT NULL, \
                 raw_sha256 TEXT NOT NULL, \
                 confirmed_at_ms INTEGER NOT NULL);",
        )
        .unwrap();
        conn.execute("INSERT INTO tasks(id) VALUES (?1)", [task_id.as_str()])
            .unwrap();
        conn.execute(
            "INSERT INTO task_archives(task_id,data,raw_length,raw_sha256,confirmed_at_ms) \
             VALUES (?1,?2,?3,?4,?5)",
            rusqlite::params![
                task_id.as_str(),
                compressed,
                raw.len() as i64,
                sha256_hex(raw),
                T0 + 1
            ],
        )
        .unwrap();
    }
    std::fs::set_permissions(&db, std::fs::Permissions::from_mode(0o600)).unwrap();

    let store = HubStore::open(&db).unwrap();
    let archive = store
        .archives_root()
        .join(format!("{}.gz", task_id.as_str()));
    assert_eq!(mode_of(&archive), 0o600);
    assert_eq!(std::fs::read(&archive).unwrap(), compressed);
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
    drop(conn);
    let download = store.read_archive(task_id.clone()).await.unwrap().unwrap();
    assert_eq!(download.bytes, raw);
    drop(store);

    let reopened = HubStore::open(&db).unwrap();
    let download = reopened.read_archive(task_id).await.unwrap().unwrap();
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
