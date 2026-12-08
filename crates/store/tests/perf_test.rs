//! Ignored performance benchmarks for the Task List index and the archive append path.
//!
//! Run with:
//! `cargo test -p myrlet-store --test perf_test -- --ignored --nocapture`
//!
//! Both benchmarks print their numbers instead of asserting timing bounds, so they are
//! reproducible evidence for the audit report rather than flaky CI gates.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use myrlet_protocol::{
    ArchiveChunkRequest, ArchiveFinalizeRequest, TaskId, TaskListQuery, WorkerId,
    MAX_ARCHIVE_CHUNK_BYTES, MAX_ARCHIVE_COMPRESSED_BYTES,
};
use myrlet_store::test_support::{in_memory_connection, open_test_database};
use myrlet_store::{access, archive, task_row};
use rusqlite::OptionalExtension;

const T0: i64 = 1_764_070_000_000;
const PERF_WORKER: &str = "wkr_perf00000000";

fn average_ms(samples: usize, mut run: impl FnMut()) -> f64 {
    run(); // warm the page cache
    let started = Instant::now();
    for _ in 0..samples {
        run();
    }
    started.elapsed().as_secs_f64() * 1000.0 / samples as f64
}

#[test]
#[ignore = "performance benchmark; run with --ignored --nocapture"]
fn global_task_list_at_100k_rows() {
    const ROWS: usize = 100_000;
    const SAMPLES: usize = 10;

    let conn = in_memory_connection().unwrap();
    {
        let tx = conn.unchecked_transaction().unwrap();
        {
            let mut insert = tx
                .prepare(
                    "INSERT INTO tasks (id, root_task_id, depth, space_id, title, \
                     definition_json, status, created_at_ms, updated_at_ms) \
                     VALUES (?1, ?1, 1, 'general', 't', '{}', 'queued', ?2, ?2)",
                )
                .unwrap();
            for index in 0..ROWS {
                insert
                    .execute(rusqlite::params![
                        format!("task_{index:08}"),
                        T0 + index as i64
                    ])
                    .unwrap();
            }
        }
        tx.commit().unwrap();
    }

    let query = TaskListQuery {
        limit: Some(500),
        ..Default::default()
    };
    let plan_with = myrlet_store::reads::explain_global_task_list(&conn)
        .unwrap()
        .join("\n");
    let with_index_ms = average_ms(SAMPLES, || {
        let (rows, _) = myrlet_store::reads::list_filtered_task_rows(&conn, &query).unwrap();
        assert_eq!(rows.len(), 500);
    });

    conn.execute_batch("DROP INDEX idx_tasks_created").unwrap();
    let plan_without = myrlet_store::reads::explain_global_task_list(&conn)
        .unwrap()
        .join("\n");
    let without_index_ms = average_ms(SAMPLES, || {
        let (rows, _) = myrlet_store::reads::list_filtered_task_rows(&conn, &query).unwrap();
        assert_eq!(rows.len(), 500);
    });
    conn.execute_batch("CREATE INDEX idx_tasks_created ON tasks(created_at_ms, id)")
        .unwrap();

    let (rows, truncated) = myrlet_store::reads::list_filtered_task_rows(&conn, &query).unwrap();
    println!(
        "global Task List: {ROWS} tasks, page {}, {SAMPLES} samples",
        rows.len()
    );
    println!("  with idx_tasks_created:    {with_index_ms:.3} ms/query");
    println!("  plan: {plan_with}");
    println!("  without idx_tasks_created: {without_index_ms:.3} ms/query");
    println!("  plan: {plan_without}");
    println!("  truncated={truncated}");
}

/// Incompressible bytes so the gzip stream stays close to the 32 MiB compressed bound.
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

/// A ~32 MiB gzip stream (stored blocks keep incompressible data within the bound).
fn build_archive() -> (Vec<u8>, Vec<u8>) {
    let raw_length = MAX_ARCHIVE_COMPRESSED_BYTES as usize - 128 * 1024;
    let raw = pseudo_random_bytes(raw_length);
    let mut encoder = GzEncoder::new(Vec::new(), Compression::none());
    encoder.write_all(&raw).unwrap();
    let compressed = encoder.finish().unwrap();
    assert!(
        compressed.len() as u64 <= MAX_ARCHIVE_COMPRESSED_BYTES,
        "benchmark archive must respect the compressed bound"
    );
    (raw, compressed)
}

fn chunks(compressed: &[u8]) -> Vec<ArchiveChunkRequest> {
    compressed
        .chunks(MAX_ARCHIVE_CHUNK_BYTES)
        .enumerate()
        .map(|(index, chunk)| ArchiveChunkRequest {
            offset: (index * MAX_ARCHIVE_CHUNK_BYTES) as u64,
            data_base64: base64::engine::general_purpose::STANDARD.encode(chunk),
        })
        .collect()
}

fn seed_archive_task(conn: &rusqlite::Connection, task_id: &TaskId) {
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, approval, created_at_ms) \
         VALUES (?1, 'x', 'approved', ?2)",
        rusqlite::params![PERF_WORKER, T0],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, status, \
         claimed_worker_id, slot_id, executor_kind, claimed_at_ms, created_at_ms, updated_at_ms) \
         VALUES (?1, ?1, 1, 'general', 't', '{}', 'dispatched', ?2, 'slot-1', 'claude', ?3, ?3, ?3)",
        rusqlite::params![task_id.as_str(), PERF_WORKER, T0],
    )
    .unwrap();
}

/// The pre-audit append shape: read the whole BLOB, concatenate, write the whole BLOB.
fn legacy_record_chunk(
    conn: &mut rusqlite::Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ArchiveChunkRequest,
    now_ms: i64,
) -> u64 {
    let chunk = base64::engine::general_purpose::STANDARD
        .decode(request.data_base64.as_bytes())
        .unwrap();
    let tx = conn.transaction().unwrap();
    let task = task_row::load_task(&tx, task_id).unwrap();
    access::require_claimant(&tx, &task, worker_id).unwrap();
    let stored: Option<Vec<u8>> = tx
        .query_row(
            "SELECT data FROM task_archives WHERE task_id = ?1",
            rusqlite::params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()
        .unwrap();
    let Some(data) = stored else {
        tx.execute(
            "INSERT INTO task_archives \
             (task_id, compression, data, created_at_ms, updated_at_ms) \
             VALUES (?1, 'gzip', ?2, ?3, ?3)",
            rusqlite::params![task_id.as_str(), chunk, now_ms],
        )
        .unwrap();
        tx.commit().unwrap();
        return chunk.len() as u64;
    };
    let accepted = data.len();
    let offset = request.offset as usize;
    if offset + chunk.len() <= accepted {
        // Benchmark chunks are sequential; an exact replay would copy nothing either way.
        tx.commit().unwrap();
        return accepted as u64;
    }
    let mut combined = data;
    combined.extend_from_slice(&chunk[accepted - offset..]);
    let received = combined.len();
    tx.execute(
        "UPDATE task_archives SET data = ?1, updated_at_ms = ?2 WHERE task_id = ?3",
        rusqlite::params![combined, now_ms, task_id.as_str()],
    )
    .unwrap();
    tx.commit().unwrap();
    received as u64
}

fn legacy_finalize(conn: &mut rusqlite::Connection, task_id: &TaskId, raw: &[u8], now_ms: i64) {
    use std::io::Read;
    let tx = conn.transaction().unwrap();
    let data: Vec<u8> = tx
        .query_row(
            "SELECT data FROM task_archives WHERE task_id = ?1",
            rusqlite::params![task_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    let mut decoder = flate2::read::GzDecoder::new(data.as_slice());
    let mut decoded = Vec::with_capacity(raw.len());
    decoder.read_to_end(&mut decoded).unwrap();
    assert_eq!(
        myrlet_protocol::sha256_hex(&decoded),
        myrlet_protocol::sha256_hex(raw)
    );
    tx.execute(
        "UPDATE task_archives SET raw_length = ?1, raw_sha256 = ?2, confirmed_at_ms = ?3, \
         updated_at_ms = ?3 WHERE task_id = ?4",
        rusqlite::params![
            raw.len() as i64,
            myrlet_protocol::sha256_hex(raw),
            now_ms,
            task_id.as_str()
        ],
    )
    .unwrap();
    tx.commit().unwrap();
}

fn database_size(path: &Path) -> (u64, u64) {
    let database = std::fs::metadata(path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    let wal_path = format!("{}-wal", path.display());
    let wal = std::fs::metadata(wal_path)
        .map(|metadata| metadata.len())
        .unwrap_or(0);
    (database, wal)
}

fn checkpoint(conn: &rusqlite::Connection) {
    conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
        .unwrap();
}

/// `tempfile` directories are not uniformly private across platforms; the store's open
/// path requires an owner-only parent.
fn private_tempdir() -> tempfile::TempDir {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    directory
}

#[test]
#[ignore = "performance benchmark; run with --ignored --nocapture"]
fn archive_append_32mib_new_vs_legacy() {
    let (raw, compressed) = build_archive();
    let requests = chunks(&compressed);
    let raw_sha256 = myrlet_protocol::sha256_hex(&raw);
    let finalize = ArchiveFinalizeRequest {
        raw_length: raw.len() as u64,
        raw_sha256: raw_sha256.clone(),
    };
    let worker_id = WorkerId::from(PERF_WORKER);

    let temp_new = private_tempdir();
    let temp_legacy = private_tempdir();
    let new_path = temp_new.path().join("hub.sqlite");
    let legacy_path = temp_legacy.path().join("hub.sqlite");
    let mut new_conn = open_test_database(&new_path).unwrap();
    let mut legacy_conn = open_test_database(&legacy_path).unwrap();
    let new_task = TaskId::new("task_perf_new");
    let legacy_task = TaskId::new("task_perf_legacy");
    seed_archive_task(&new_conn, &new_task);
    seed_archive_task(&legacy_conn, &legacy_task);

    let started = Instant::now();
    for (index, request) in requests.iter().enumerate() {
        archive::record_archive_chunk(
            &mut new_conn,
            &worker_id,
            &new_task,
            request,
            T0 + index as i64,
        )
        .unwrap();
    }
    archive::finalize_archive(&mut new_conn, &worker_id, &new_task, &finalize, T0 + 10_000)
        .unwrap();
    let new_elapsed = started.elapsed();

    let started = Instant::now();
    for (index, request) in requests.iter().enumerate() {
        legacy_record_chunk(
            &mut legacy_conn,
            &worker_id,
            &legacy_task,
            request,
            T0 + index as i64,
        );
    }
    legacy_finalize(&mut legacy_conn, &legacy_task, &raw, T0 + 10_000);
    let legacy_elapsed = started.elapsed();

    checkpoint(&new_conn);
    checkpoint(&legacy_conn);
    let (new_db, new_wal) = database_size(&new_path);
    let (legacy_db, legacy_wal) = database_size(&legacy_path);

    println!(
        "archive append: {} compressed bytes in {} chunks ({} raw bytes)",
        compressed.len(),
        requests.len(),
        raw.len()
    );
    println!("  new incremental-BLOB path: {:?}", new_elapsed);
    println!("  legacy read-concat-write:  {:?}", legacy_elapsed);
    println!(
        "  DB+WAL after finalize: new={} + {} bytes, legacy={} + {} bytes",
        new_db, new_wal, legacy_db, legacy_wal
    );

    let download = archive::read_archive(&new_conn, &new_task)
        .unwrap()
        .expect("confirmed archive");
    assert_eq!(download.raw_sha256, raw_sha256);
    assert_eq!(download.bytes.len(), raw.len());
}
