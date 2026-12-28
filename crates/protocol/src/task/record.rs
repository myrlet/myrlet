use std::fmt;

use serde::{Deserialize, Serialize};

use super::{CancelState, Dependency, DependencyCondition, TaskDefinition, TaskStatus};
use crate::activity::RunRecord;
use crate::deliverable::Deliverable;
use crate::id::{SlotId, TaskId, WorkerId};
use crate::inventory::ExecutorKind;
use crate::round::RoundStats;

/// Derived per-status counts for a Task subtree; never changes the Parent's status.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtreeCounts {
    pub total: u64,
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

/// One declared dependency that is not yet satisfied, with its condition and current state.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlockingDependency {
    pub task_id: TaskId,
    pub status: TaskStatus,
    #[serde(default)]
    pub condition: DependencyCondition,
}

/// Authoritative Hub-owned Task record returned by Task reads.
///
/// The claim fields are written by the committed claim and released only when proven safe;
/// the one Deliverable holds the Task Result, Artifact metadata, and Links; the Round
/// aggregates are derived from durable Rounds; the run record holds the final native facts.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskRecord {
    pub id: TaskId,
    pub root_task_id: TaskId,
    pub depth: u8,
    pub status: TaskStatus,
    /// Stored owner; `null` for a Task submitted by the Admin.
    pub owner_worker_id: Option<WorkerId>,
    /// Immutable audit provenance: the Worker that created the Task, or `null` for Admin.
    #[serde(default)]
    pub created_by_worker_id: Option<WorkerId>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    /// When the Hub first observed this Task terminal (`finished`, `failed`, or `cancelled`).
    ///
    /// `null` only for legacy rows that predate the lifecycle stamp; such a Task is never
    /// archived and never allows a Worker-local cleanup.
    #[serde(default)]
    pub terminal_at_ms: Option<i64>,
    /// When the Hub marked the terminal Task Archived, 24 hours after `terminal_at_ms`.
    ///
    /// Archived is a lifecycle attribute, not a `status`; `null` until the sweep marks it.
    #[serde(default)]
    pub archived_at_ms: Option<i64>,
    /// When the Hub stored `finished`; it never changes after the Task reaches `finished`,
    /// and it stays `null` for a Task that failed or was cancelled before it finished.
    pub finished_at_ms: Option<i64>,
    /// Readable abnormal-termination diagnostic captured from Worker stderr (at most
    /// [`crate::MAX_FAILURE_DIAGNOSTIC_BYTES`] UTF-8 bytes); absent unless a zero-round
    /// `terminated` report supplied one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure_diagnostic: Option<String>,
    pub task: TaskDefinition,
    /// Dependencies that are not `finished`, with their status, in Task-ID order.
    #[serde(default)]
    pub blocked_by: Vec<BlockingDependency>,
    /// Claiming Worker; `null` while the Task is unclaimed.
    pub claimed_worker_id: Option<WorkerId>,
    /// Claiming Slot; `null` while the Task is unclaimed.
    pub slot_id: Option<SlotId>,
    /// Executor kind resolved by the claim.
    pub executor_kind: Option<ExecutorKind>,
    /// When the claim committed.
    pub claimed_at_ms: Option<i64>,
    /// When the Hub released the claim after confirmed Finish. It stays `null` while the
    /// claim is retained, including through `idle` and terminal cancellation of live work.
    #[serde(default)]
    pub claim_released_at_ms: Option<i64>,
    /// Whether the claiming Worker's current connection is live. Connectivity is exposed
    /// separately and never overrides the last confirmed lifecycle state.
    #[serde(default)]
    pub worker_online: bool,
    /// Whether the current connection proves a usable live native control channel for this
    /// Task. Derived from freshness data only, never from the stored status or Activity.
    #[serde(default)]
    pub control_available: bool,
    pub cancel_state: Option<CancelState>,
    pub cancel_reason: Option<String>,
    /// The last idle input the serialized driver conclusively rejected; used to correlate a
    /// pending `append` wait without inferring a start from a previous idle.
    #[serde(default)]
    pub last_rejected_request_id: Option<String>,
    /// The Task's one Deliverable: Result, confirmed Artifacts, and Links.
    pub deliverable: Deliverable,
    /// Derived Round aggregates: the open Round, observed/settled counts, known steps,
    /// active time, and attributed usage. Never stored at Task level.
    #[serde(default)]
    pub rounds: RoundStats,
    /// Number of stored Activity items; the Snapshot carries only this count.
    #[serde(default)]
    pub activity_count: u64,
    /// The Task's one run record, when the Worker reported one.
    pub run: Option<RunRecord>,
    pub subtree: SubtreeCounts,
}

impl fmt::Debug for TaskRecord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TaskRecord")
            .field("id", &self.id)
            .field("status", &self.status)
            .field("depth", &self.depth)
            .finish_non_exhaustive()
    }
}

/// Limited one-hop projection of a Task related to a Worker's assigned Task.
///
/// It carries only relationship identifiers, title, status, and hierarchy/dependency
/// relationships. A worker-tier read never receives the related Task's prompt, input,
/// metadata, claim, Progress, Result, Summary, run record, or Activity.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RelatedTaskSummary {
    pub id: TaskId,
    pub parent_task_id: Option<TaskId>,
    pub depth: u8,
    #[serde(default)]
    pub dependencies: Vec<Dependency>,
    #[serde(default)]
    pub blocked_by: Vec<BlockingDependency>,
    pub title: String,
    pub status: TaskStatus,
}

impl fmt::Debug for RelatedTaskSummary {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RelatedTaskSummary")
            .field("id", &self.id)
            .field("status", &self.status)
            .field("depth", &self.depth)
            .finish_non_exhaustive()
    }
}

/// `task.owner_changed` event payload, written on every takeover.
///
/// `previousOwnerWorkerId` is `null` when the Task had no owner. The event lives only
/// within the fixed retention window, so it is a bounded record, not a permanent audit trail.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskOwnerChangedPayload {
    pub task_id: TaskId,
    pub previous_owner_worker_id: Option<WorkerId>,
    pub owner_worker_id: Option<WorkerId>,
    pub by_admin: bool,
}
