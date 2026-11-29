//! Hub HTTP DTOs for Task coordination and fleet reads (`camelCase` on the wire).
//!
//! Task mutations carry no `expectedTaskVersion`: safety comes from the single SQLite
//! writer checking preconditions inside each transaction, plus the unique claim.

use serde::{Deserialize, Serialize};

use crate::id::{TaskId, WorkerId};
use crate::snapshot::{SnapshotTaskSummary, SnapshotWorker};
use crate::task::{RelatedTaskSummary, TaskRecord, TaskRouting};

/// Stable error body; never leaks internal SQLite causes.
///
/// A permission-tier denial carries the required tier and the caller's current tier so a
/// client can explain the failure without inventing its own policy. Both are absent on
/// every other error, including `401`, which must not describe the credential, and the
/// ownership denial `403 NotTaskOwner`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorResponse {
    pub error: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tier: Option<String>,
}

/// Process liveness probe body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: String,
    pub version: String,
}

/// `POST /v1/enrollment-codes` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateEnrollmentCodeRequest {
    pub ttl_seconds: Option<u64>,
    pub suggested_worker_id: Option<WorkerId>,
}

/// `POST /v1/enrollment-codes` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateEnrollmentCodeResponse {
    pub enrollment_code: String,
    pub expires_at_ms: i64,
    pub suggested_worker_id: Option<WorkerId>,
}

/// `POST /v1/pair` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairWorkerRequest {
    pub enrollment_code: String,
    pub worker_id: Option<WorkerId>,
}

/// `POST /v1/pair` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PairWorkerResponse {
    pub hub_id: String,
    pub worker_id: WorkerId,
    pub credential: String,
}

/// `POST /v1/workers/{id}/rotate` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RotateWorkerCredentialResponse {
    pub hub_id: String,
    pub worker_id: WorkerId,
    pub credential: String,
}

/// `POST /v1/tasks` response: the authorized Task and whether it became `queued`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitTaskResponse {
    pub task: TaskRecord,
    /// `true` when every prerequisite was already `finished` and the Task is `queued`.
    pub eligible: bool,
}

/// Fields a principal with authority may still change while a Task is unclaimed.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingTaskUpdate {
    #[serde(default)]
    pub dependencies: Option<Vec<TaskId>>,
    #[serde(default)]
    pub routing: Option<TaskRouting>,
}

/// `POST /v1/tasks/{id}` request: edits to an unclaimed Task.
///
/// `parentTaskId`, `sourceTaskId`, and `clientRef` are immutable, so no field here may
/// change them. There is no version fence.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateTaskRequest {
    #[serde(flatten)]
    pub update: PendingTaskUpdate,
}

/// `POST /v1/tasks/{id}/cancel` request.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelTaskRequest {
    pub reason: Option<String>,
}

/// `POST /v1/tasks/{id}/finish` request for a coordination-only Task.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FinishTaskRequest {}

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

/// `GET /v1/tasks/{id}` response: the Task within the caller's visibility.
///
/// Owner, Admin, and the claiming Worker receive the full `task`; a Worker reading a
/// directly related Task receives only `summary` (with empty `related`). The `related`
/// list accompanies a full Task read and holds one-hop related Tasks as limited summaries.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskReadResponse {
    /// The full Task record, present when the caller may read it in full.
    pub task: Option<TaskRecord>,
    /// Present instead of `task` when the caller may read only a related Task.
    pub summary: Option<RelatedTaskSummary>,
    #[serde(default)]
    pub related: Vec<RelatedTaskSummary>,
    /// `true` when more related Tasks exist than the bounded response carries.
    #[serde(default)]
    pub related_truncated: bool,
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

/// `GET /v1/tasks` response: bounded Task summaries plus the Snapshot event cursor.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskListResponse {
    pub tasks: Vec<SnapshotTaskSummary>,
    pub total_tasks: u64,
    pub truncated: bool,
    pub event_cursor: u64,
}

/// `GET /v1/workers` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerListResponse {
    pub workers: Vec<SnapshotWorker>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn update_request_flattens_pending_fields_without_a_version() {
        let request: UpdateTaskRequest =
            serde_json::from_str(r#"{"dependencies":["task_a"]}"#).unwrap();
        assert_eq!(
            request.update.dependencies,
            Some(vec![TaskId::new("task_a")])
        );
        assert!(request.update.routing.is_none());
        assert!(serde_json::from_str::<UpdateTaskRequest>(
            r#"{"expectedTaskVersion":3,"dependencies":["task_a"]}"#
        )
        .is_err());
        assert!(serde_json::from_str::<UpdateTaskRequest>(r#"{"title":"no"}"#).is_err());
    }

    #[test]
    fn cancel_and_finish_and_owner_requests_carry_no_version() {
        let cancel: CancelTaskRequest = serde_json::from_str(r#"{"reason":"stop"}"#).unwrap();
        assert_eq!(cancel.reason.as_deref(), Some("stop"));
        assert!(serde_json::from_str::<CancelTaskRequest>(
            r#"{"expectedTaskVersion":3,"reason":"stop"}"#
        )
        .is_err());
        assert!(serde_json::from_str::<FinishTaskRequest>(r#"{"expectedTaskVersion":3}"#).is_err());
        assert_eq!(
            serde_json::from_str::<TakeOwnershipRequest>("{}").unwrap(),
            TakeOwnershipRequest {}
        );
    }
}
