//! One losslessly compressed Harness stdout archive per Task.
//!
//! The Worker uploads a gzip stream in bounded, retry-safe chunks. Only a contiguous
//! compressed prefix is durable; a repeated chunk is verified against that prefix instead
//! of being duplicated. Finalization decompresses the stored bytes and checks the declared
//! uncompressed length and SHA-256 before the archive becomes downloadable. Expiry removes
//! the archive row only; the Task row is untouched.

use std::io::Read;

use base64::Engine;
use flate2::read::GzDecoder;
use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    sha256_hex, ArchiveChunkReceipt, ArchiveChunkRequest, ArchiveFinalizeReceipt,
    ArchiveFinalizeRequest, HubEventEnvelope, TaskId, WorkerId, ARCHIVE_COMPRESSION_GZIP,
    MAX_ARCHIVE_CHUNK_BYTES,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::load_task;

pub const EVENT_ARCHIVE: &str = "task.archive";

/// One confirmed archive read: the exact uncompressed stdout bytes and their metadata.
pub struct ArchiveDownload {
    pub raw_length: u64,
    pub raw_sha256: String,
    pub bytes: Vec<u8>,
}

struct StoredArchive {
    data: Vec<u8>,
    raw_length: Option<i64>,
    raw_sha256: Option<String>,
    confirmed_at_ms: Option<i64>,
    expires_at_ms: Option<i64>,
}

fn load_archive(conn: &Connection, task_id: &TaskId) -> Result<Option<StoredArchive>, StoreError> {
    conn.query_row(
        "SELECT data, raw_length, raw_sha256, confirmed_at_ms, expires_at_ms \
         FROM task_archives WHERE task_id = ?1",
        params![task_id.as_str()],
        |row| {
            Ok(StoredArchive {
                data: row.get(0)?,
                raw_length: row.get(1)?,
                raw_sha256: row.get(2)?,
                confirmed_at_ms: row.get(3)?,
                expires_at_ms: row.get(4)?,
            })
        },
    )
    .optional()
    .map_err(StoreError::from)
}

/// Decompress and independently verify one stored gzip stream.
///
/// The declared uncompressed length bounds the read, so a malicious or corrupt stream
/// cannot expand without limit. A stream whose real length or digest differs is rejected.
fn verify_declared(
    stored: &[u8],
    raw_length: u64,
    raw_sha256: &str,
) -> Result<Vec<u8>, StoreError> {
    let expected = usize::try_from(raw_length)
        .map_err(|_| StoreError::invalid("archive raw length is out of range"))?;
    let mut decoder = GzDecoder::new(stored);
    let mut bytes = Vec::new();
    // One extra byte distinguishes "exactly the declared length" from "longer".
    decoder
        .by_ref()
        .take((expected as u64).saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|_| StoreError::ArchiveVerificationFailed)?;
    if bytes.len() != expected || sha256_hex(&bytes) != raw_sha256 {
        return Err(StoreError::ArchiveVerificationFailed);
    }
    Ok(bytes)
}

/// Decode and bound one wire chunk.
fn decode_chunk(request: &ArchiveChunkRequest) -> Result<Vec<u8>, StoreError> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(request.data_base64.as_bytes())
        .map_err(|_| StoreError::invalid("archive chunk is not valid base64"))?;
    if bytes.len() > MAX_ARCHIVE_CHUNK_BYTES {
        return Err(StoreError::invalid(
            "archive chunk exceeds the maximum chunk size",
        ));
    }
    Ok(bytes)
}

/// Store one archive chunk for a Task this Worker claimed.
///
/// A chunk at an already received offset must equal the stored bytes; a chunk that starts
/// within the accepted prefix may extend it. This makes a retried or interrupted transfer
/// idempotent. Once confirmed, later chunks are ignored.
pub fn record_archive_chunk(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ArchiveChunkRequest,
    now_ms: i64,
) -> Result<ArchiveChunkReceipt, StoreError> {
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let chunk = decode_chunk(request)?;

    let stored = load_archive(&tx, task_id)?;
    let Some(stored) = stored else {
        if request.offset != 0 {
            return Err(StoreError::ArchiveOffsetGap);
        }
        tx.execute(
            "INSERT INTO task_archives \
             (task_id, compression, data, created_at_ms, updated_at_ms) \
             VALUES (?1, ?2, ?3, ?4, ?4)",
            params![task_id.as_str(), ARCHIVE_COMPRESSION_GZIP, chunk, now_ms],
        )?;
        tx.commit()?;
        return Ok(ArchiveChunkReceipt {
            task_id: task_id.clone(),
            received_bytes: chunk.len() as u64,
            confirmed: false,
            duplicate: false,
        });
    };

    if stored.confirmed_at_ms.is_some() {
        // A confirmed archive is immutable; a replayed chunk is a harmless duplicate.
        tx.commit()?;
        return Ok(ArchiveChunkReceipt {
            task_id: task_id.clone(),
            received_bytes: stored.data.len() as u64,
            confirmed: true,
            duplicate: true,
        });
    }

    let accepted_bytes = stored.data.len();
    let accepted = accepted_bytes as u64;
    let offset = request.offset;
    if offset > accepted {
        return Err(StoreError::ArchiveOffsetGap);
    }
    let offset = usize::try_from(offset)
        .map_err(|_| StoreError::invalid("archive chunk offset is out of range"))?;
    if offset + chunk.len() <= accepted_bytes {
        if stored.data[offset..offset + chunk.len()] != chunk[..] {
            return Err(StoreError::ArchiveConflict);
        }
        tx.commit()?;
        return Ok(ArchiveChunkReceipt {
            task_id: task_id.clone(),
            received_bytes: accepted,
            confirmed: false,
            duplicate: true,
        });
    }
    // The retry overlaps the accepted prefix and extends it; the overlap must match.
    let overlap = accepted_bytes - offset;
    if stored.data[offset..] != chunk[..overlap] {
        return Err(StoreError::ArchiveConflict);
    }
    // Append in Rust: SQLite's `||` operator coerces blobs to text and would corrupt the
    // compressed stream.
    let mut combined = stored.data;
    combined.extend_from_slice(&chunk[overlap..]);
    let received_bytes = combined.len() as u64;
    tx.execute(
        "UPDATE task_archives SET data = ?1, updated_at_ms = ?2 WHERE task_id = ?3",
        params![combined, now_ms, task_id.as_str()],
    )?;
    tx.commit()?;
    Ok(ArchiveChunkReceipt {
        task_id: task_id.clone(),
        received_bytes,
        confirmed: false,
        duplicate: false,
    })
}

/// Verify the declared uncompressed length and digest, then confirm the one archive.
///
/// A repeated finalization with the same declaration is an idempotent duplicate. A
/// mismatch discards the receiving bytes so the Worker can upload a clean stream again.
pub fn finalize_archive(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    request: &ArchiveFinalizeRequest,
    now_ms: i64,
    retention_ms: i64,
) -> Result<(ArchiveFinalizeReceipt, Option<HubEventEnvelope>), StoreError> {
    if !is_lowercase_sha256(&request.raw_sha256) {
        return Err(StoreError::invalid(
            "archive rawSha256 must be 64 lowercase hex characters",
        ));
    }
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let stored = load_archive(&tx, task_id)?.ok_or(StoreError::NotFound)?;

    if stored.confirmed_at_ms.is_some() {
        let (Some(raw_length), Some(raw_sha256), Some(expires_at_ms)) = (
            stored.raw_length,
            stored.raw_sha256.clone(),
            stored.expires_at_ms,
        ) else {
            return Err(StoreError::corrupt(
                "a confirmed archive is missing its verified metadata",
            ));
        };
        let raw_length = u64::try_from(raw_length)
            .map_err(|_| StoreError::corrupt("archive length is negative"))?;
        if raw_length != request.raw_length || raw_sha256 != request.raw_sha256 {
            return Err(StoreError::ArchiveConflict);
        }
        tx.commit()?;
        return Ok((
            ArchiveFinalizeReceipt {
                task_id: task_id.clone(),
                confirmed: true,
                raw_length,
                raw_sha256,
                expires_at_ms,
                duplicate: true,
            },
            None,
        ));
    }

    // Verify before confirmation. A mismatch throws away the receiving stream so a retry
    // starts from an empty prefix instead of re-verifying known-bad bytes forever.
    let bytes = match verify_declared(&stored.data, request.raw_length, &request.raw_sha256) {
        Ok(bytes) => bytes,
        Err(error) => {
            tx.execute(
                "DELETE FROM task_archives WHERE task_id = ?1 AND confirmed_at_ms IS NULL",
                params![task_id.as_str()],
            )?;
            tx.commit()?;
            return Err(error);
        }
    };
    drop(bytes);
    let expires_at_ms = now_ms.saturating_add(retention_ms);
    tx.execute(
        "UPDATE task_archives SET raw_length = ?1, raw_sha256 = ?2, confirmed_at_ms = ?3, \
         expires_at_ms = ?4, updated_at_ms = ?3 WHERE task_id = ?5",
        params![
            i64::try_from(request.raw_length)
                .map_err(|_| StoreError::invalid("archive raw length is out of range"))?,
            request.raw_sha256,
            now_ms,
            expires_at_ms,
            task_id.as_str()
        ],
    )?;
    let event = insert_event(
        &tx,
        EVENT_ARCHIVE,
        &serde_json::json!({ "taskId": task_id.as_str() }),
        now_ms,
    )?;
    tx.commit()?;
    Ok((
        ArchiveFinalizeReceipt {
            task_id: task_id.clone(),
            confirmed: true,
            raw_length: request.raw_length,
            raw_sha256: request.raw_sha256.clone(),
            expires_at_ms,
            duplicate: false,
        },
        Some(event),
    ))
}

fn is_lowercase_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Read and re-verify one confirmed archive. `None` when no confirmed archive is retained.
pub fn read_archive(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<ArchiveDownload>, StoreError> {
    let Some(stored) = load_archive(conn, task_id)? else {
        return Ok(None);
    };
    let (Some(raw_length), Some(raw_sha256)) = (stored.raw_length, stored.raw_sha256) else {
        return Ok(None);
    };
    if stored.confirmed_at_ms.is_none() {
        return Ok(None);
    }
    let raw_length =
        u64::try_from(raw_length).map_err(|_| StoreError::corrupt("archive length is negative"))?;
    let bytes = verify_declared(&stored.data, raw_length, &raw_sha256).map_err(|_| {
        StoreError::corrupt("a stored archive no longer matches its confirmed checksum")
    })?;
    Ok(Some(ArchiveDownload {
        raw_length,
        raw_sha256,
        bytes,
    }))
}

/// Whether a confirmed archive is currently retained for the Task.
pub fn archive_confirmed(conn: &Connection, task_id: &TaskId) -> Result<bool, StoreError> {
    let confirmed: Option<Option<i64>> = conn
        .query_row(
            "SELECT confirmed_at_ms FROM task_archives WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| row.get::<_, Option<i64>>(0),
        )
        .optional()?;
    Ok(confirmed.flatten().is_some())
}

/// Delete expired confirmed archives and abandoned partial uploads; never touches Tasks.
pub fn prune_archives(
    conn: &Connection,
    now_ms: i64,
    retention_ms: i64,
) -> Result<usize, StoreError> {
    let abandoned_before = now_ms.saturating_sub(retention_ms);
    let deleted = conn.execute(
        "DELETE FROM task_archives WHERE \
         (confirmed_at_ms IS NOT NULL AND expires_at_ms IS NOT NULL AND expires_at_ms <= ?1) \
         OR (confirmed_at_ms IS NULL AND updated_at_ms <= ?2)",
        params![now_ms, abandoned_before],
    )?;
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;
    use myrlet_protocol::{SlotId, TaskDefinition, WorkspaceId};
    use std::io::Write;

    fn gzip(bytes: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(bytes).unwrap();
        encoder.finish().unwrap()
    }

    fn setup() -> (Connection, TaskId) {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn).unwrap();
        let task_id = TaskId::new("task_archive");
        let now: i64 = 1_700_000_000_000;
        let definition = TaskDefinition {
            client_ref: None,
            parent_task_id: None,
            source_task_id: None,
            dependencies: Vec::new(),
            workspace_id: WorkspaceId::new("general"),
            tags: Vec::new(),
            title: "archive".into(),
            prompt: "p".into(),
            input: None,
            expected_output: None,
            external_references: Vec::new(),
            routing: Default::default(),
            execution: Default::default(),
            metadata: Default::default(),
        };
        let worker_id = WorkerId::new("wkr_000000000001");
        conn.execute(
            "INSERT INTO workers (worker_id, token_sha256, approval, created_at_ms) \
             VALUES (?1, 'x', 'approved', ?2)",
            params![worker_id.as_str(), now],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, workspace_id, title, definition_json, \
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

    #[test]
    fn a_retried_and_interrupted_transfer_confirms_one_byte_exact_archive() {
        let (mut conn, task_id) = setup();
        let worker_id = WorkerId::new("wkr_000000000001");
        let raw = b"{\"type\":\"unknown\"}\nnot json\nlast line no newline";
        let compressed = gzip(raw);
        let split = compressed.len() / 2;

        // First chunk, then the same retry: idempotent.
        let first = record_archive_chunk(
            &mut conn,
            &worker_id,
            &task_id,
            &chunk(0, &compressed[..split]),
            1,
        )
        .unwrap();
        assert_eq!(first.received_bytes, split as u64);
        let duplicate = record_archive_chunk(
            &mut conn,
            &worker_id,
            &task_id,
            &chunk(0, &compressed[..split]),
            2,
        )
        .unwrap();
        assert!(duplicate.duplicate);
        assert_eq!(duplicate.received_bytes, split as u64);

        // Resume at the acknowledged offset.
        record_archive_chunk(
            &mut conn,
            &worker_id,
            &task_id,
            &chunk(split as u64, &compressed[split..]),
            3,
        )
        .unwrap();
        let receipt = finalize_archive(
            &mut conn,
            &worker_id,
            &task_id,
            &ArchiveFinalizeRequest {
                raw_length: raw.len() as u64,
                raw_sha256: sha256_hex(raw),
            },
            4,
            1000,
        )
        .unwrap()
        .0;
        assert!(receipt.confirmed);
        assert_eq!(receipt.expires_at_ms, 1004);

        let download = read_archive(&conn, &task_id).unwrap().expect("archive");
        assert_eq!(download.bytes, raw);
        assert_eq!(download.raw_sha256, sha256_hex(raw));

        // A repeated finalization is an idempotent duplicate.
        let again = finalize_archive(
            &mut conn,
            &worker_id,
            &task_id,
            &ArchiveFinalizeRequest {
                raw_length: raw.len() as u64,
                raw_sha256: sha256_hex(raw),
            },
            5,
            1000,
        )
        .unwrap()
        .0;
        assert!(again.confirmed);
        assert!(again.duplicate);
    }

    #[test]
    fn a_checksum_mismatch_rejects_and_discards_the_receiving_archive() {
        let (mut conn, task_id) = setup();
        let worker_id = WorkerId::new("wkr_000000000001");
        let raw = b"hello";
        let compressed = gzip(raw);
        record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &compressed), 1).unwrap();
        let error = finalize_archive(
            &mut conn,
            &worker_id,
            &task_id,
            &ArchiveFinalizeRequest {
                raw_length: raw.len() as u64,
                raw_sha256: "0".repeat(64),
            },
            2,
            1000,
        )
        .unwrap_err();
        assert!(matches!(error, StoreError::ArchiveVerificationFailed));
        assert!(read_archive(&conn, &task_id).unwrap().is_none());
        assert!(!archive_confirmed(&conn, &task_id).unwrap());
    }

    #[test]
    fn an_empty_stdout_round_trips_as_zero_bytes() {
        let (mut conn, task_id) = setup();
        let worker_id = WorkerId::new("wkr_000000000001");
        let compressed = gzip(b"");
        record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &compressed), 1).unwrap();
        let receipt = finalize_archive(
            &mut conn,
            &worker_id,
            &task_id,
            &ArchiveFinalizeRequest {
                raw_length: 0,
                raw_sha256: sha256_hex(b""),
            },
            2,
            1000,
        )
        .unwrap()
        .0;
        assert!(receipt.confirmed);
        let download = read_archive(&conn, &task_id).unwrap().expect("archive");
        assert!(download.bytes.is_empty());
        assert_eq!(download.raw_length, 0);
    }

    #[test]
    fn expiry_removes_the_archive_but_not_the_task() {
        let (mut conn, task_id) = setup();
        let worker_id = WorkerId::new("wkr_000000000001");
        let compressed = gzip(b"x");
        record_archive_chunk(&mut conn, &worker_id, &task_id, &chunk(0, &compressed), 1).unwrap();
        finalize_archive(
            &mut conn,
            &worker_id,
            &task_id,
            &ArchiveFinalizeRequest {
                raw_length: 1,
                raw_sha256: sha256_hex(b"x"),
            },
            2,
            1000,
        )
        .unwrap();
        assert_eq!(prune_archives(&conn, 1002, 1000).unwrap(), 1);
        assert!(read_archive(&conn, &task_id).unwrap().is_none());
        let tasks: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM tasks WHERE id = ?1",
                params![task_id.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(tasks, 1, "archive expiry preserves the Task");
    }

    #[test]
    fn a_gap_or_conflicting_chunk_is_rejected_without_changing_the_prefix() {
        let (mut conn, task_id) = setup();
        let worker_id = WorkerId::new("wkr_000000000001");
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
}
