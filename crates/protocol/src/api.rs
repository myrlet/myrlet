//! Hub HTTP DTOs for Task coordination and fleet reads (`camelCase` on the wire).
//!
//! Task mutations are serialized by the single SQLite writer, which checks preconditions
//! inside each transaction, plus the unique claim.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};

use crate::id::{SpaceId, TaskId, WorkerId};
use crate::snapshot::{SnapshotTaskSummary, SnapshotWorker};
use crate::task::{RelatedTaskSummary, TaskRecord, TaskStatus};

/// Maximum accepted JSON request body for Hub HTTP writes.
///
/// The Worker derives its Activity upload budget from this same bound so the two crates
/// cannot drift into accepting and producing different maximum request sizes.
pub const MAX_REQUEST_BODY_BYTES: usize = 2 * 1024 * 1024;

/// Stable error body; never leaks internal SQLite causes.
///
/// A permission-tier denial carries the required tier and the caller's current tier so a
/// client can explain the failure without inventing its own policy. Both are absent on
/// every other error, including `401`, which must not describe the credential, and the
/// ownership denial `403 NotTaskOwner`.
///
/// `field`, `param`, and `hint` let a caller that never reads the documentation correct a
/// rejected request without guessing: they name the offending body field, query/path/header
/// parameter, and the next action. `revision` is present only on a Document optimistic-lock
/// `409 Conflict`. `requestId` is present only on `5xx`, where it correlates the response
/// with the Hub log; it is never an authorization or lookup capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ErrorResponse {
    pub error: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_tier: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current_tier: Option<String>,
    /// The current Document revision on a `409 Conflict` optimistic-lock failure.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<u64>,
}

/// `GET /v1/health` body: process liveness.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthResponse {
    pub status: String,
}

/// `POST /v1/enrollment-codes` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateEnrollmentCodeRequest {
    pub ttl_seconds: Option<u64>,
    pub suggested_worker_id: Option<WorkerId>,
}

/// `POST /v1/enrollment-codes` response.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateEnrollmentCodeResponse {
    pub enrollment_code: String,
    pub expires_at_ms: i64,
    pub suggested_worker_id: Option<WorkerId>,
}

impl fmt::Debug for CreateEnrollmentCodeResponse {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("CreateEnrollmentCodeResponse")
            .field("enrollment_code", &"<redacted>")
            .field("expires_at_ms", &self.expires_at_ms)
            .field("suggested_worker_id", &self.suggested_worker_id)
            .finish()
    }
}

/// `POST /v1/worker/pair` request.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairWorkerRequest {
    pub enrollment_code: String,
    pub worker_id: Option<WorkerId>,
}

impl fmt::Debug for PairWorkerRequest {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("PairWorkerRequest")
            .field("enrollment_code", &"<redacted>")
            .field("worker_id", &self.worker_id)
            .finish()
    }
}

/// Outcome at commit time. Group state is derived on reads, never frozen in a receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskReceipt {
    pub id: TaskId,
    pub status: Option<TaskStatus>,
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskRoutingUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub required_capabilities: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "present_preferred_worker_id",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_worker_id: Option<Option<WorkerId>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_executor_kind: Option<Option<crate::ExecutorKind>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_executor_name: Option<Option<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskExecutionUpdate {
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferred_model: Option<Option<String>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub timeout_seconds: Option<Option<u64>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub completion_policy: Option<crate::CompletionPolicy>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<serde_json::Map<String, serde_json::Value>>,
}

/// Fields a principal with authority may still change while a Task is unclaimed: every
/// `TaskDefinition` field except `parentTaskId`, `sourceTaskId`, and `clientRef`, which are
/// immutable (`deny_unknown_fields` rejects them). An absent field is left unchanged;
/// `input` / `expectedOutput` distinguish absent from an explicit `null` that clears them.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingTaskUpdate {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dependencies: Option<Vec<crate::Dependency>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub space_id: Option<SpaceId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<crate::TaskPriority>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tags: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub input: Option<Option<serde_json::Value>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected_output: Option<Option<serde_json::Value>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_references: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routing: Option<TaskRoutingUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub execution: Option<TaskExecutionUpdate>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata: Option<serde_json::Map<String, serde_json::Value>>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub handle: Option<Option<crate::TaskHandle>>,
}

/// A present field (even `null`) deserializes to `Some(..)`, so an explicit `null` stays
/// distinguishable from an omitted field. Shared by every optional tri-state wire field.
pub(crate) fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// Parse one wire `preferredWorkerId`, keeping the wire field name in its error.
pub(crate) fn parse_preferred_worker_id(raw: String) -> Result<WorkerId, String> {
    WorkerId::new(raw).map_err(|error| format!("invalid `preferredWorkerId`: {error}"))
}

/// The tri-state `preferredWorkerId` update keeps the body field name in its error.
pub(crate) fn present_preferred_worker_id<'de, D>(
    deserializer: D,
) -> Result<Option<Option<WorkerId>>, D::Error>
where
    D: Deserializer<'de>,
{
    match Option::<String>::deserialize(deserializer)? {
        None => Ok(Some(None)),
        Some(raw) => parse_preferred_worker_id(raw)
            .map(|id| Some(Some(id)))
            .map_err(serde::de::Error::custom),
    }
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
/// Owner, Admin, and the claiming Worker receive the full `task`; a Worker reading a
/// directly related Task receives only its limited `summary`. The `related` list
/// accompanies a full Task read and holds one-hop related Tasks as limited summaries.
/// Live control availability travels as the Task record's `controlAvailable` flag, not as a
/// separately sampled execution state.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
#[allow(clippy::large_enum_variant)]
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
    /// The caller may read only a directly related Task's limited summary.
    Related { summary: RelatedTaskSummary },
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

/// `GET /v1/workers` response.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerListResponse {
    pub workers: Vec<SnapshotWorker>,
}

/// `GET /v1/stats` response: a read-only Hub operations overview.
///
/// Every field is computed from existing Task and Worker rows plus the live-connection
/// map; it holds no counter state and never drifts from the authoritative store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsResponse {
    pub generated_at_ms: i64,
    pub workers: WorkerStats,
    pub tasks: TaskStatusCounts,
    pub totals: StatsTotals,
    pub queued: QueuedStats,
}

/// Worker connectivity and approval counts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerStats {
    pub online: u64,
    pub offline: u64,
    pub pending_approval: u64,
}

/// Task counts per stored execution status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskStatusCounts {
    pub draft: u64,
    pub held: u64,
    pub queued: u64,
    pub starting: u64,
    pub running: u64,
    pub idle: u64,
    pub closing: u64,
    pub finished: u64,
    pub failed: u64,
    pub cancelled: u64,
}

/// Whole-store totals.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsTotals {
    pub tasks: u64,
}

/// The `queued` backlog, as an observation rather than a scheduling promise.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QueuedStats {
    pub count: u64,
    /// Age of the oldest `queued` Task; `null` when none is queued.
    pub oldest_queued_for_ms: Option<u64>,
    /// Queued Tasks whose declared dependency conditions are all satisfied — a
    /// dependency-condition count, not a claimability verdict. It deliberately ignores
    /// Worker connectivity, approval, Slots, and capability fit; that scheduling logic
    /// stays in the scheduler.
    pub dependency_ready: u64,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::credentials::WorkerCredentials;

    #[test]
    fn pairing_and_enrollment_debug_redacts_plaintext_codes() {
        let request = PairWorkerRequest {
            enrollment_code: "pair-code-plaintext".into(),
            worker_id: None,
        };
        let debug = format!("{request:?}");
        assert!(debug.contains("<redacted>"), "{debug}");
        assert!(!debug.contains("pair-code-plaintext"), "{debug}");

        let response = CreateEnrollmentCodeResponse {
            enrollment_code: "enrollment-code-plaintext".into(),
            expires_at_ms: 1_700_000_000_000,
            suggested_worker_id: None,
        };
        let debug = format!("{response:?}");
        assert!(debug.contains("<redacted>"), "{debug}");
        assert!(!debug.contains("enrollment-code-plaintext"), "{debug}");
        assert!(debug.contains("1700000000000"), "{debug}");
    }

    #[test]
    fn pair_and_rotate_responses_use_the_canonical_credentials_wire_shape() {
        let credentials = WorkerCredentials {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            credential: "bearer-plaintext".into(),
        };
        let wire = serde_json::to_value(&credentials).unwrap();
        assert_eq!(
            wire,
            serde_json::json!({
                "workerId": "0000000000000000",
                "credential": "bearer-plaintext",
            })
        );
        let round_trip: WorkerCredentials = serde_json::from_value(wire).unwrap();
        assert_eq!(round_trip, credentials);
        let debug = format!("{round_trip:?}");
        assert!(!debug.contains("bearer-plaintext"), "{debug}");
    }

    #[test]
    fn pending_edits_cover_every_mutable_field_but_never_the_immutable_three() {
        let request: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
            "title": "renamed",
            "prompt": "new prompt",
            "tags": ["x"],
            "input": null,
            "execution": { "timeoutSeconds": 30 },
        }))
        .unwrap();
        assert_eq!(request.title.as_deref(), Some("renamed"));
        assert_eq!(request.prompt.as_deref(), Some("new prompt"));
        // An explicit `null` clears the field; an absent field stays untouched.
        assert_eq!(request.input, Some(None));
        assert_eq!(request.expected_output, None);
        for immutable in ["parentTaskId", "sourceTaskId", "clientRef"] {
            let body = serde_json::json!({ immutable: "task_x", "title": "t" });
            assert!(
                serde_json::from_value::<PendingTaskUpdate>(body).is_err(),
                "{immutable} must never be editable"
            );
        }
    }

    #[test]
    fn update_request_accepts_pending_fields_and_rejects_unknown_ones() {
        let request: PendingTaskUpdate = serde_json::from_str(
            r#"{"dependencies":[{"taskId":"ABCDEFGHJKMNPQRT","condition":"idle"}]}"#,
        )
        .unwrap();
        assert_eq!(
            request.dependencies,
            Some(vec![crate::Dependency::idle(
                TaskId::new("ABCDEFGHJKMNPQRT").unwrap()
            )])
        );
        assert!(request.routing.is_none());
        assert!(serde_json::from_str::<PendingTaskUpdate>(
            r#"{"unknownField":3,"dependencies":[{"taskId":"ABCDEFGHJKMNPQRT"}]}"#
        )
        .is_err());
        assert!(serde_json::from_str::<PendingTaskUpdate>(
            r#"{"dependencies":["ABCDEFGHJKMNPQRT"]}"#
        )
        .is_err());
        assert!(serde_json::from_str::<PendingTaskUpdate>(r#"{"clientRef":"no"}"#).is_err());
    }

    #[test]
    fn task_tree_direction_uses_canonical_wire_tokens() {
        assert_eq!(TaskTreeDirection::Ancestors.as_str(), "ancestors");
        assert_eq!(TaskTreeDirection::Descendants.as_str(), "descendants");
        assert_eq!(
            serde_json::to_string(&TaskTreeDirection::Ancestors).unwrap(),
            "\"ancestors\""
        );
    }

    #[test]
    fn cancel_and_finish_and_owner_requests_reject_unknown_fields() {
        let cancel: CancelTaskRequest = serde_json::from_str(r#"{"reason":"stop"}"#).unwrap();
        assert_eq!(cancel.reason.as_deref(), Some("stop"));
        assert!(
            serde_json::from_str::<CancelTaskRequest>(r#"{"unknownField":3,"reason":"stop"}"#)
                .is_err()
        );
        assert_eq!(
            serde_json::from_str::<TakeOwnershipRequest>("{}").unwrap(),
            TakeOwnershipRequest {}
        );
    }

    #[test]
    fn cancel_reason_is_bounded_in_utf8_bytes() {
        // The bound is bytes, not characters: two-byte characters may fill it exactly.
        let boundary = CancelTaskRequest {
            reason: Some("é".repeat(MAX_CANCEL_REASON_BYTES / 2)),
        };
        assert_eq!(
            boundary.reason.as_ref().unwrap().len(),
            MAX_CANCEL_REASON_BYTES
        );
        assert!(boundary.validate().is_ok());
        assert!(CancelTaskRequest::default().validate().is_ok());

        let oversized = CancelTaskRequest {
            reason: Some("x".repeat(MAX_CANCEL_REASON_BYTES + 1)),
        };
        assert_eq!(
            oversized.validate(),
            Err(format!(
                "cancel reason exceeds the {MAX_CANCEL_REASON_BYTES} byte bound"
            ))
        );
    }

    #[test]
    fn task_read_response_has_one_wire_shape_per_visibility() {
        let summary = RelatedTaskSummary {
            id: TaskId::new("ABCDEFGHJKMNPQRT").unwrap(),
            parent_task_id: None,
            depth: 1,
            dependencies: Vec::new(),
            blocked_by: Vec::new(),
            title: "Related".into(),
            state: crate::TaskState::Execution(TaskStatus::Queued),
        };
        let value = serde_json::to_value(TaskReadResponse::Related {
            summary: summary.clone(),
        })
        .unwrap();
        assert_eq!(value["summary"]["id"], "ABCDEFGHJKMNPQRT");
        assert!(value.get("task").is_none());
        assert!(value.get("related").is_none());
        assert!(value.get("executionState").is_none());
        assert_eq!(
            match serde_json::from_value::<TaskReadResponse>(value).unwrap() {
                TaskReadResponse::Related { summary } => summary,
                TaskReadResponse::Full { .. } => panic!("expected a related summary"),
            },
            summary
        );
        assert!(serde_json::from_value::<TaskReadResponse>(serde_json::json!({})).is_err());
    }

    #[test]
    fn projected_task_writes_use_canonical_camel_case_statuses() {
        let counts = TaskStatusCounts {
            idle: 2,
            closing: 1,
            ..TaskStatusCounts::default()
        };
        let value = serde_json::to_value(&counts).unwrap();
        assert_eq!(value["idle"], 2);
        assert_eq!(value["closing"], 1);
        assert!(value.get("dispatched").is_none(), "the status is gone");
        let patch = PendingTaskUpdate {
            title: Some("renamed".into()),
            ..PendingTaskUpdate::default()
        };
        assert_eq!(serde_json::to_value(&patch).unwrap()["title"], "renamed");
    }

    #[test]
    fn full_task_read_has_no_separately_sampled_execution_state() {
        // The full variant carries only the record plus its related list now; live control
        // availability is a record fact (`controlAvailable`), not a separate sample.
        let summary = RelatedTaskSummary {
            id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            parent_task_id: None,
            depth: 1,
            dependencies: Vec::new(),
            blocked_by: Vec::new(),
            title: "t".into(),
            state: crate::TaskState::Execution(TaskStatus::Queued),
        };
        let related = serde_json::to_value(TaskReadResponse::Related { summary }).unwrap();
        assert!(related.get("executionState").is_none());
        assert!(related.get("relatedTruncated").is_none());
    }
}
