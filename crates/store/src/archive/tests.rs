//! Store-level archive tests: retry-safe chunks, verification, bounds, conflict recovery,
//! retention, and byte-exact reads.

use super::*;
use base64::Engine;
use flate2::write::GzEncoder;
use flate2::Compression;
use protocol::{
    sha256_hex, ArchiveChunkRequest, SlotId, SpaceId, TaskDefinition, MAX_ARCHIVE_CHUNK_BYTES,
    MAX_ARCHIVE_COMPRESSED_BYTES, MAX_ARCHIVE_UNCOMPRESSED_BYTES,
};
use std::io::Write;

fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
    encoder.write_all(bytes).unwrap();
    encoder.finish().unwrap()
}

fn setup() -> (Connection, TaskId) {
    let conn = Connection::open_in_memory().unwrap();
    crate::schema::initialize(&conn, false).unwrap();
    let task_id = TaskId::new("task_archive");
    let now: i64 = 1_700_000_000_000;
    let definition = TaskDefinition {
        kind: Default::default(),
        client_ref: None,
        parent_task_id: None,
        source_task_id: None,
        dependencies: Vec::new(),
        space_id: SpaceId::new("general"),
        tags: Vec::new(),
        title: "archive".into(),
        prompt: "p".into(),
        input: None,
        expected_output: None,
        external_references: Vec::new(),
        routing: Default::default(),
        execution: Default::default(),
        repeat: false,
        metadata: Default::default(),
    };
    let worker_id = WorkerId::new("0000000000010000");
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, approval, created_at_ms) \
         VALUES (?1, 'x', 'approved', ?2)",
        params![worker_id.as_str(), now],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
         status, claimed_worker_id, slot_id, executor_kind, claimed_at_ms, created_at_ms, \
         updated_at_ms) VALUES (?1, ?1, 1, 'general', 't', ?2, 'dispatched', ?3, ?4, 'claude', \
         ?5, ?5, ?5)",
        params![
            task_id.as_str(),
            serde_json::to_string(&definition).unwrap(),
            worker_id.as_str(),
            SlotId::new("slot-1").as_str(),
            now
        ],
    )
    .unwrap();
    (conn, task_id)
}

fn chunk(offset: u64, bytes: &[u8]) -> ArchiveChunkRequest {
    ArchiveChunkRequest {
        offset,
        data_base64: base64::engine::general_purpose::STANDARD.encode(bytes),
    }
}

fn finalize_request(raw: &[u8]) -> ArchiveFinalizeRequest {
    ArchiveFinalizeRequest {
        raw_length: raw.len() as u64,
        raw_sha256: sha256_hex(raw),
    }
}

fn worker() -> WorkerId {
    WorkerId::new("0000000000010000")
}

#[test]
fn a_retried_and_interrupted_transfer_confirms_one_byte_exact_archive() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let raw = b"{\"type\":\"unknown\"}\nnot json\nlast line no newline";
    let compressed = gzip(raw);
    let split = compressed.len() / 2;

    let first = record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &compressed[..split]),
        1,
    )
    .unwrap();
    assert_eq!(first.received_bytes, split as u64);
    // The same retry changes nothing.
    let duplicate = record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &compressed[..split]),
        2,
    )
    .unwrap();
    assert_eq!(duplicate.received_bytes, split as u64);
    assert!(!duplicate.confirmed);

    // Resume at the acknowledged offset.
    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(split as u64, &compressed[split..]),
        3,
    )
    .unwrap();
    let receipt = finalize_archive(&mut conn, &worker_id, &task_id, &finalize_request(raw), 4)
        .unwrap()
        .0;
    assert!(receipt.confirmed);

    let download = read_archive(&conn, &task_id).unwrap().expect("archive");
    assert_eq!(download.bytes, raw);
    assert_eq!(download.raw_sha256, sha256_hex(raw));

    // A repeated finalization is an idempotent duplicate.
    let again = finalize_archive(&mut conn, &worker_id, &task_id, &finalize_request(raw), 5)
        .unwrap()
        .0;
    assert!(again.confirmed);
}

#[test]
fn a_fresh_attempt_discovers_the_acknowledged_prefix_from_offset_zero() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let raw = b"prefix discovery";
    let compressed = gzip(raw);
    let split = compressed.len() / 2;
    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &compressed[..split]),
        1,
    )
    .unwrap();

    // A restarted Worker does not persist its upload offset. It recompresses the same bytes
    // and resends from zero; the receipt reports the prefix the Hub already owns.
    let discovered = record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &compressed[..split]),
        2,
    )
    .unwrap();
    assert_eq!(discovered.received_bytes, split as u64);

    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(discovered.received_bytes, &compressed[split..]),
        3,
    )
    .unwrap();
    assert!(
        finalize_archive(&mut conn, &worker_id, &task_id, &finalize_request(raw), 4,)
            .unwrap()
            .0
            .confirmed
    );
}

#[test]
fn a_checksum_mismatch_rejects_and_discards_the_receiving_archive() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let raw = b"hello";
    record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &gzip(raw)), 1).unwrap();
    let error = finalize_archive(
        &mut conn,
        &worker_id,
        &task_id,
        &ArchiveFinalizeRequest {
            raw_length: raw.len() as u64,
            raw_sha256: "0".repeat(64),
        },
        2,
    )
    .unwrap_err();
    assert!(matches!(error, StoreError::ArchiveVerificationFailed));
    assert!(read_archive(&conn, &task_id).unwrap().is_none());
}

#[test]
fn an_empty_stdout_round_trips_as_zero_bytes() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &gzip(b"")), 1).unwrap();
    let receipt = finalize_archive(
        &mut conn,
        &worker_id,
        &task_id,
        &ArchiveFinalizeRequest {
            raw_length: 0,
            raw_sha256: sha256_hex(b""),
        },
        2,
    )
    .unwrap()
    .0;
    assert!(receipt.confirmed);
    let download = read_archive(&conn, &task_id).unwrap().expect("archive");
    assert!(download.bytes.is_empty());
    assert_eq!(download.raw_length, 0);
}

#[test]
fn a_confirmed_or_partial_archive_is_never_deleted_by_hub_retention() {
    let (conn, task_id) = setup();
    let mut conn = conn;
    let worker_id = worker();
    record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &gzip(b"x")), 1).unwrap();
    finalize_archive(
        &mut conn,
        &worker_id,
        &task_id,
        &ArchiveFinalizeRequest {
            raw_length: 1,
            raw_sha256: sha256_hex(b"x"),
        },
        2,
    )
    .unwrap();

    // The Hub sweep marks terminal Tasks Archived but never deletes archive rows, whether
    // confirmed or a partial upload, no matter how far in the future it runs.
    let far_future = 10 * 365 * 24 * 60 * 60 * 1_000;
    crate::tasks::archive_terminal_tasks(&conn, far_future).unwrap();
    assert!(
        read_archive(&conn, &task_id).unwrap().is_some(),
        "a confirmed archive survives Hub retention"
    );

    let partial_task = TaskId::new("task_partial");
    conn.execute(
        "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
         status, claimed_worker_id, slot_id, executor_kind, claimed_at_ms, created_at_ms, \
         updated_at_ms) VALUES (?1, ?1, 1, 'general', 't', '{}', 'dispatched', ?2, 'slot-1', \
         'claude', 1, 1, 1)",
        params![partial_task.as_str(), worker_id.as_str()],
    )
    .unwrap();
    record_archive_chunk(
        &mut conn,
        &worker_id,
        &partial_task,
        &chunk(0, &gzip(b"partial")),
        1,
    )
    .unwrap();
    crate::tasks::archive_terminal_tasks(&conn, far_future).unwrap();
    assert!(
        read_archive(&conn, &partial_task).unwrap().is_none(),
        "a partial upload is never exposed as a confirmed archive"
    );
    let rows: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM task_archives WHERE task_id = ?1",
            params![partial_task.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "a partial upload row survives Hub retention");

    let tasks: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM tasks WHERE id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tasks, 1, "task retention never deletes the Task");
}

#[test]
fn a_gap_or_conflicting_mid_prefix_chunk_is_rejected_without_changing_the_prefix() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let compressed = gzip(b"abcdef");
    record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &compressed), 1).unwrap();
    assert!(matches!(
        record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(1, b"zz"), 2).unwrap_err(),
        StoreError::ArchiveConflict
    ));
    let mut other = setup().0;
    assert!(matches!(
        record_archive_chunk(&mut other, &worker_id, &task_id, &chunk(5, b"x"), 2).unwrap_err(),
        StoreError::ArchiveOffsetGap
    ));
}

#[test]
fn a_conflicting_overlap_that_extends_the_prefix_is_rejected_without_changing_it() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let raw = b"abcdef";
    let compressed = gzip(raw);
    let split = compressed.len() / 2;
    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &compressed[..split]),
        1,
    )
    .unwrap();

    // Start one byte inside the accepted prefix and extend beyond its end. The overlap
    // conflicts, so the Hub must reject the chunk before appending any new bytes.
    let mut conflicting = vec![compressed[split - 1] ^ 0xff];
    conflicting.extend_from_slice(b"extension");
    assert!(matches!(
        record_archive_chunk(
            &mut conn,
            &worker_id,
            &task_id,
            &chunk((split - 1) as u64, &conflicting),
            2,
        )
        .unwrap_err(),
        StoreError::ArchiveConflict
    ));

    // The stored prefix is untouched: the correct remainder still completes and verifies.
    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(split as u64, &compressed[split..]),
        3,
    )
    .unwrap();
    assert!(
        finalize_archive(&mut conn, &worker_id, &task_id, &finalize_request(raw), 4,)
            .unwrap()
            .0
            .confirmed
    );
    assert_eq!(
        read_archive(&conn, &task_id)
            .unwrap()
            .expect("archive")
            .bytes,
        raw
    );
}

#[test]
fn a_conflicting_offset_zero_chunk_replaces_the_unconfirmed_prefix() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let first = b"stream one";
    let second = b"a completely changed stream";
    let first_gzip = gzip(first);
    record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &first_gzip), 1).unwrap();

    // A restarted Worker recompresses a changed source. Offset zero is authoritative for an
    // unconfirmed prefix, so the replacement converges instead of conflicting forever.
    let replaced =
        record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &gzip(second)), 2).unwrap();
    assert_eq!(replaced.received_bytes, gzip(second).len() as u64);
    assert!(!replaced.confirmed);

    let receipt = finalize_archive(
        &mut conn,
        &worker_id,
        &task_id,
        &finalize_request(second),
        3,
    )
    .unwrap()
    .0;
    assert!(receipt.confirmed);
    assert_eq!(
        read_archive(&conn, &task_id)
            .unwrap()
            .expect("archive")
            .bytes,
        second
    );
}

#[test]
fn an_abandoned_partial_upload_is_retained_and_can_be_completed() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let raw = b"after a long pause";
    let compressed = gzip(raw);
    let split = compressed.len() / 2;
    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &compressed[..split]),
        1,
    )
    .unwrap();

    // Hub retention never deletes a partial upload; a fresh attempt still finds and extends it.
    crate::tasks::archive_terminal_tasks(&conn, i64::MAX / 2).unwrap();
    let uploaded = record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &compressed),
        1003,
    )
    .unwrap();
    assert_eq!(uploaded.received_bytes, compressed.len() as u64);
    assert!(
        finalize_archive(
            &mut conn,
            &worker_id,
            &task_id,
            &finalize_request(raw),
            1004,
        )
        .unwrap()
        .0
        .confirmed
    );
}

#[test]
fn an_oversized_declared_length_is_rejected_without_confirmation() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &gzip(b"small")),
        1,
    )
    .unwrap();
    let error = finalize_archive(
        &mut conn,
        &worker_id,
        &task_id,
        &ArchiveFinalizeRequest {
            raw_length: MAX_ARCHIVE_UNCOMPRESSED_BYTES + 1,
            raw_sha256: sha256_hex(b"small"),
        },
        2,
    )
    .unwrap_err();
    assert!(matches!(error, StoreError::ArchiveTooLarge));
    assert!(read_archive(&conn, &task_id).unwrap().is_none());
}

#[test]
fn a_chunk_beyond_the_compressed_bound_is_rejected() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    // The bound is checked before the offset gap, so even an absurd offset fails explicitly.
    let error = record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(MAX_ARCHIVE_COMPRESSED_BYTES, b"x"),
        1,
    )
    .unwrap_err();
    assert!(matches!(error, StoreError::ArchiveTooLarge));

    // The per-chunk bound remains a distinct `InvalidInput` failure.
    let too_big = vec![0u8; MAX_ARCHIVE_CHUNK_BYTES + 1];
    let error =
        record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &too_big), 2).unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)));
}

/// The logical prefix lives in `received_bytes`; `data` is a capacity buffer that is over
/// allocated while receiving and trimmed to exactly the confirmed stream.
#[test]
fn the_capacity_buffer_is_trimmed_to_the_confirmed_prefix() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let raw = b"capacity accounting";
    let compressed = gzip(raw);
    let split = compressed.len() / 2;

    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(0, &compressed[..split]),
        1,
    )
    .unwrap();
    let (capacity, received): (i64, i64) = conn
        .query_row(
            "SELECT length(data), received_bytes FROM task_archives WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(received, split as i64);
    assert!(
        capacity >= received,
        "the physical BLOB is a capacity buffer: {capacity} >= {received}"
    );

    record_archive_chunk(
        &mut conn,
        &worker_id,
        &task_id,
        &chunk(split as u64, &compressed[split..]),
        2,
    )
    .unwrap();
    finalize_archive(&mut conn, &worker_id, &task_id, &finalize_request(raw), 3).unwrap();

    let (capacity, received, confirmed): (i64, i64, Option<i64>) = conn
        .query_row(
            "SELECT length(data), received_bytes, confirmed_at_ms \
             FROM task_archives WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(received, compressed.len() as i64);
    assert_eq!(
        capacity, received,
        "confirmation trims the capacity buffer to the exact stream"
    );
    assert!(confirmed.is_some());
}

/// Replacing a longer unconfirmed prefix with a shorter one shrinks the logical length while
/// the physical capacity can stay as it was.
#[test]
fn an_offset_zero_replacement_shorter_than_the_prefix_updates_the_logical_length() {
    let (mut conn, task_id) = setup();
    let worker_id = worker();
    let first = b"a first stream that is definitely longer than the replacement";
    let second = b"short";
    record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &gzip(first)), 1).unwrap();
    let capacity_before: i64 = conn
        .query_row(
            "SELECT length(data) FROM task_archives WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();

    let replacement = gzip(second);
    let receipt =
        record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &replacement), 2).unwrap();
    assert_eq!(receipt.received_bytes, replacement.len() as u64);

    let (capacity_after, received): (i64, i64) = conn
        .query_row(
            "SELECT length(data), received_bytes FROM task_archives WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(received, replacement.len() as i64);
    assert_eq!(
        capacity_after, capacity_before,
        "a shorter replacement can keep the existing capacity"
    );

    finalize_archive(
        &mut conn,
        &worker_id,
        &task_id,
        &finalize_request(second),
        3,
    )
    .unwrap();
    let download = read_archive(&conn, &task_id).unwrap().expect("archive");
    assert_eq!(download.bytes, second);
}
