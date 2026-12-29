//! Task management, tree/list read, and cancel wire DTOs.

use serde::{Deserialize, Serialize};

use crate::id::{SpaceId, TaskId, WorkerId};
use crate::snapshot::SnapshotTaskSummary;
use crate::task::{RelatedTaskSummary, TaskRecord, TaskStatus};

/// Outcome at commit time.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskReceipt {
    pub id: TaskId,
    pub status: TaskStatus,
    pub owner_worker_id: Option<WorkerId>,
}

/// `POST /v1/tasks` response: the authorized Task and whether it became `queued`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitTaskResponse {
    pub task: TaskReceipt,
    /// `true` when every prerequisite was already `finished` and the Task is `queued`.
    pub eligible: bool,
}

/// `POST /v1/tasks/{id}/trigger` request. It carries no fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TriggerTaskRequest {}

/// `POST /v1/tasks/{id}/trigger` response: the released Task ID, its new status, and the
/// optional successor draft a repeat draft created in the same transaction.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TriggerTaskResponse {
    /// The existing Task ID that was released; it never changes.
    pub task_id: TaskId,
    /// `queued` when readiness was satisfied, otherwise `held`.
    pub status: TaskStatus,
}

/// Maximum accepted [`CancelTaskRequest::reason`] length in UTF-8 bytes.
///
/// The reason is stored on the Task row and replayed inside a `task.cancel` frame, so this
/// bound keeps every accepted cancellation well inside [`crate::MAX_WS_FRAME_BYTES`].
pub const MAX_CANCEL_REASON_BYTES: usize = 4 * 1024;

/// `POST /v1/tasks/{id}/cancel` request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelTaskRequest {
    pub reason: Option<String>,
}

impl CancelTaskRequest {
    /// Reject an oversized reason before any durable mutation.
    pub fn validate(&self) -> Result<(), String> {
        if self
            .reason
            .as_ref()
            .is_some_and(|reason| reason.len() > MAX_CANCEL_REASON_BYTES)
        {
            return Err(format!(
                "cancel reason exceeds the {MAX_CANCEL_REASON_BYTES} byte bound"
            ));
        }
        Ok(())
    }
}

/// `POST /v1/tasks/{id}/owner` request: take ownership. It carries no fields.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TakeOwnershipRequest {}

/// Direction of a bounded Task tree read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskTreeDirection {
    Ancestors,
    Descendants,
}

impl TaskTreeDirection {
    /// Canonical wire token.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ancestors => "ancestors",
            Self::Descendants => "descendants",
        }
    }
}

/// `GET /v1/tasks/{id}` response: the Task within the caller's visibility.
///
/// Owner, Admin, the claiming Worker, and a Worker with Space read access receive the full
/// `task` plus its bounded `related` one-hop summaries. Live control availability travels
/// as the Task record's `controlAvailable` flag, not as a separately sampled execution
/// state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum TaskReadResponse {
    /// The caller may read the Task in full, with its one-hop related Tasks.
    Full {
        task: TaskRecord,
        #[serde(default)]
        related: Vec<RelatedTaskSummary>,
        /// `true` when more related Tasks exist than the bounded response carries.
        #[serde(default)]
        related_truncated: bool,
    },
}

/// `GET /v1/tasks/{id}/tree` response: a Task plus its bounded Task records.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskTreeResponse {
    /// The anchored Task.
    pub root_task_id: TaskId,
    pub tasks: Vec<TaskRecord>,
    /// Direct related Tasks as limited summaries; Owner and Admin reads leave this empty.
    #[serde(default)]
    pub related: Vec<RelatedTaskSummary>,
    /// `true` when the bounded related-Task page was exceeded.
    #[serde(default)]
    pub related_truncated: bool,
    pub truncated: bool,
}

/// Archive filter for `GET /v1/tasks`: include every Task (the default), exclude archived
/// Tasks, or return archived Tasks only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum TaskArchiveFilter {
    /// No archive predicate; the default that preserves the existing list behavior.
    #[default]
    Include,
    /// `archived_at_ms IS NULL`.
    Exclude,
    /// `archived_at_ms IS NOT NULL`.
    Only,
}

wire_tokens! {
    TaskArchiveFilter {
        Include => "include",
        Exclude => "exclude",
        Only => "only",
    }
}

/// Default page size of a Task list read.
pub const DEFAULT_TASK_LIST_LIMIT: usize = 500;
/// Maximum page size of a Task list read.
pub const MAX_TASK_LIST_LIMIT: usize = 2_000;

/// `GET /v1/tasks` filters and keyset pagination.
///
/// Every field is optional: an absent filter is not applied, an absent `limit` uses the
/// default page bound, and an absent `cursor` starts from the newest Task. The cursor is
/// the opaque `nextCursor` a previous page returned, so paging continues strictly after
/// the last returned Task by `(createdAtMs, id)`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TaskListQuery {
    pub status: Option<TaskStatus>,
    pub parent_task_id: Option<TaskId>,
    pub space_id: Option<SpaceId>,
    pub claimed_worker_id: Option<WorkerId>,
    pub owner_worker_id: Option<WorkerId>,
    pub archived: TaskArchiveFilter,
    pub limit: Option<usize>,
    pub cursor: Option<String>,
}

/// One decoded keyset cursor: the last returned Task's position.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskCursor {
    pub created_at_ms: i64,
    pub id: TaskId,
}

impl TaskCursor {
    /// Opaque wire form; clients never parse it.
    pub fn encode(&self) -> String {
        format!("{}:{}", self.created_at_ms, self.id.as_str())
    }

    /// Decode a cursor previously produced by [`TaskCursor::encode`]; `None` when malformed.
    pub fn decode(raw: &str) -> Option<Self> {
        let (created, id) = raw.split_once(':')?;
        let created_at_ms = created.parse::<i64>().ok()?;
        if created_at_ms.to_string() != created {
            return None;
        }
        let id = TaskId::new(id).ok()?;
        Some(Self { created_at_ms, id })
    }
}

/// `GET /v1/tasks` response: bounded Task summaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskListResponse {
    pub tasks: Vec<SnapshotTaskSummary>,
    pub total_tasks: u64,
    pub truncated: bool,
    /// Opaque cursor for the next page; `null` on the last page.
    #[serde(default)]
    pub next_cursor: Option<String>,
}
