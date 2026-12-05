//! Losslessly compressed per-Task Harness stdout archive (`harness-integration.md#raw-archive`).
//!
//! The Worker compresses the exact `events.jsonl` bytes into one gzip stream and uploads it
//! in bounded chunks. The Hub acknowledges a contiguous prefix, verifies the declared
//! uncompressed length and SHA-256 at finalization, and then serves the exact bytes back on
//! an authorized download. There is one archive per Task; chunk state is transient and a
//! repeated chunk or finalization is idempotent.

use crate::id::TaskId;
use serde::{Deserialize, Serialize};

/// Compression applied to the archive stream before transfer.
pub const ARCHIVE_COMPRESSION_GZIP: &str = "gzip";

/// Maximum raw compressed bytes carried by one chunk request. Base64 plus JSON framing still
/// leaves ample room below the fixed 2 MiB request-body bound.
pub const MAX_ARCHIVE_CHUNK_BYTES: usize = 512 * 1024;

/// Fixed bound on the total compressed archive (32 MiB). The Hub refuses a chunk that would
/// push the received stream past it, and the Worker refuses to upload a larger stream.
pub const MAX_ARCHIVE_COMPRESSED_BYTES: u64 = 32 * 1024 * 1024;

/// Fixed bound on the uncompressed stdout archive (128 MiB). The Hub enforces it
/// independently of the Worker-declared `rawLength`, so a forged declaration cannot drive
/// unbounded decompression.
pub const MAX_ARCHIVE_UNCOMPRESSED_BYTES: u64 = 128 * 1024 * 1024;

/// `POST /v1/worker/tasks/{taskId}/archive/chunks`: append one compressed chunk.
///
/// `offset` is the byte offset in the compressed stream. A chunk at an already received
/// offset must match the stored prefix exactly, so an interrupted transfer can be retried
/// from the last acknowledged offset.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveChunkRequest {
    pub offset: u64,
    /// Base64 of the compressed bytes (standard alphabet, padded).
    pub data_base64: String,
}

/// Acknowledgement of one archive chunk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveChunkReceipt {
    pub task_id: TaskId,
    /// Compressed bytes durably accepted so far (the contiguous prefix length).
    pub received_bytes: u64,
    /// Whether the archive is already confirmed; a later chunk is ignored.
    pub confirmed: bool,
}

/// `POST /v1/worker/tasks/{taskId}/archive/finalize`: declare the uncompressed stream.
///
/// The Hub decompresses its stored compressed bytes and accepts the archive only when both
/// the declared length and SHA-256 match.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveFinalizeRequest {
    pub raw_length: u64,
    /// Lowercase hex SHA-256 of the exact uncompressed stdout bytes.
    pub raw_sha256: String,
}

/// Acknowledgement of archive finalization.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveFinalizeReceipt {
    pub task_id: TaskId,
    pub confirmed: bool,
    /// When the Hub expires the archive; the Task itself is not deleted.
    pub expires_at_ms: i64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chunk_and_finalize_dtos_use_camel_case_and_reject_unknown_fields() {
        let chunk: ArchiveChunkRequest =
            serde_json::from_str(r#"{"offset":1024,"dataBase64":"AAEC"}"#).unwrap();
        assert_eq!(chunk.offset, 1024);
        assert_eq!(chunk.data_base64, "AAEC");
        assert!(serde_json::from_str::<ArchiveChunkRequest>(
            r#"{"offset":0,"dataBase64":"","unknown":1}"#
        )
        .is_err());

        let finalize: ArchiveFinalizeRequest =
            serde_json::from_str(r#"{"rawLength":7,"rawSha256":"abc"}"#).unwrap();
        assert_eq!(finalize.raw_length, 7);
        assert_eq!(finalize.raw_sha256, "abc");
        assert!(serde_json::from_str::<ArchiveFinalizeRequest>(r#"{"rawLength":7}"#).is_err());
    }

    #[test]
    fn receipts_serialize_camel_case() {
        let receipt = ArchiveFinalizeReceipt {
            task_id: TaskId::new("task_1"),
            confirmed: true,
            expires_at_ms: 42,
        };
        let value = serde_json::to_value(&receipt).unwrap();
        assert_eq!(value["taskId"], "task_1");
        assert_eq!(value["expiresAtMs"], 42);
        assert_eq!(value["confirmed"], true);

        let chunk = ArchiveChunkReceipt {
            task_id: TaskId::new("task_1"),
            received_bytes: 512,
            confirmed: false,
        };
        let value = serde_json::to_value(&chunk).unwrap();
        assert_eq!(value["receivedBytes"], 512);
        assert_eq!(value["confirmed"], false);
    }
}
