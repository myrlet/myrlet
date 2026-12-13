//! Raw stdout is one gzip object. Its declaration describes the original bytes.
use crate::TaskId;
use serde::{Deserialize, Serialize};
/// Total binary transfer budget. Idle reads have a separate shorter bound.
pub const UPLOAD_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(600);
pub const MAX_ARCHIVE_COMPRESSED_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_ARCHIVE_UNCOMPRESSED_BYTES: u64 = 128 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ArchiveMetadata {
    pub raw_length: u64,
    pub raw_sha256: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchiveReceipt {
    pub task_id: TaskId,
    pub confirmed: bool,
}
