//! Harness activity timeline, run record, and the upload/read wire DTOs
//! (`harness-integration.md#activity-capture`, `hub-api.md#activity-item`).
//!
//! Activity is parsed by the claiming Worker from the Harness's own structured stdout and
//! uploaded over Hub HTTP. It is upserted by `(taskId, seq)`, never changes Task status,
//! and is not a verdict. The synthetic startup prompt is not an Activity item: the
//! submitted Task prompt lives on the Task and the exact raw stdout lives in the archive.
//!
//! One canonical `ActivityItem` is shared by Worker uploads, Hub storage, and Web reads.
//! `kind` selects the typed `data` payload; the common optional fields carry source
//! provenance only for diagnostics and never select the renderer.

use serde::{Deserialize, Serialize};

use crate::id::TaskId;

mod item;
mod preview;
mod run;

#[cfg(test)]
mod tests;

pub use item::*;
pub use run::*;

#[cfg(test)]
use preview::split_output_preview;

/// Upper bound on the `text` of one final output item (`ActivityData::Output`).
///
/// It matches the existing Activity message-text bound, so a captured canonical final
/// output never exceeds the size an ordinary assistant message already may.
pub const MAX_OUTPUT_TEXT_BYTES: usize = 64 * 1024;

/// Upper bound on a `toolCall` output preview (`ToolCallData::output`), in UTF-8 bytes.
///
/// Activity is a timeline preview; the exact stdout remains in the raw Task archive. An
/// oversized output keeps a UTF-8-safe head and tail around an explicit truncation marker,
/// and the item records `truncated: true` with `originalBytes`.
pub const MAX_TOOL_OUTPUT_PREVIEW_BYTES: usize = 4 * 1024;

/// Maximum serialized `payload_json` bytes for one persisted `toolCall` Activity item.
///
/// JSON escaping can make a 4 KiB raw preview larger on disk, so the Hub guardrail enforces
/// this whole-row byte budget and shrinks the preview (or stores the canonical `omitted`
/// placeholder when non-output fields alone exceed it).
pub const MAX_TOOL_CALL_PAYLOAD_BYTES: usize = 8 * 1024;

/// Upper bound on a `reasoning` text preview (`ReasoningData::text`), in UTF-8 bytes.
///
/// Activity is a timeline preview; exact emitted reasoning remains in the raw Task archive.
/// Oversized text keeps a UTF-8-safe head and tail around an explicit truncation marker.
pub const MAX_REASONING_TEXT_BYTES: usize = 8 * 1024;

/// Maximum serialized `payload_json` bytes for one persisted `reasoning` Activity item.
///
/// JSON escaping can make an 8 KiB raw preview larger on disk, so the Hub guardrail enforces
/// this whole-row byte budget and shrinks the text (or stores the canonical `omitted`
/// placeholder when non-text fields alone exceed it).
pub const MAX_REASONING_PAYLOAD_BYTES: usize = 8 * 1024;

/// `POST /v1/worker/tasks/{taskId}/activity` request: the run record and Activity items.
///
/// `items` are upserted by `(taskId, seq)`; `run` merges field by field. Round settlement
/// and the canonical final output travel on the ordered lifecycle report, not here.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ActivityUploadRequest {
    pub run: Option<RunRecord>,
    #[serde(default)]
    pub items: Vec<ActivityItem>,
}

/// Acknowledgement of one Activity upload.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityUploadReceipt {
    pub task_id: TaskId,
    /// Items accepted for persistence by this upload (each replacing the row with its
    /// `seq`). Omitted plain per-step lifecycle items are not counted.
    pub stored: u64,
    /// Whether any stored Activity item row or run field changed.
    pub changed: bool,
}

/// `GET /v1/tasks/{id}/activity?after=<seq>&limit=<n>` response: a `seq`-ordered
/// page of this Task. Activity is not filtered by Round.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ActivityPage {
    pub task_id: TaskId,
    pub items: Vec<ActivityItem>,
    /// Cursor for the next page: pass as `after`. Only present when more items exist.
    pub next_seq: Option<u64>,
    /// `true` when more Activity items exist beyond this page.
    pub truncated: bool,
}
