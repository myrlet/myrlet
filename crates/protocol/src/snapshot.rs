//! Global Snapshot and Hub event stream wire DTOs (`GET /v1/snapshot`, SSE).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::id::{SlotId, SpaceId, TaskId, WorkerId};
use crate::inventory::ExecutorKind;
use crate::inventory::WorkerInventory;
use crate::metrics::WorkerMetricsSummary;
use crate::round::RoundStats;
use crate::task::{BlockingDependency, CancelState, SubtreeCounts};
use crate::trust::{PermissionTier, WorkerApprovalStatus};

/// One Worker as it appears in the Global Snapshot and the Worker list.
///
/// The Snapshot is a bounded, potentially stale read model for observation and
/// presentation; it is not an authority for concurrency control. It carries the reported
/// scheduling inventory, the Hub-stored `name` and `roles`, and the derived
/// `unknownCapabilities` list, but no configuration revision or apply state.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotWorker {
    pub worker_id: WorkerId,
    pub online: bool,
    pub revoked: bool,
    pub approval: WorkerApprovalStatus,
    /// Server-controlled tier of this Worker principal; never supplied by the client.
    pub permission_tier: PermissionTier,
    pub last_seen_at_ms: Option<i64>,
    /// Tasks this Worker currently claims and that are not yet terminal.
    pub active_tasks: u64,
    /// Latest inventory reported in `worker.hello`; `null` before the first report.
    pub inventory: Option<WorkerInventory>,
    /// Reported capability names absent from the Hub capability list; derived, never stored.
    #[serde(default)]
    pub unknown_capabilities: Vec<String>,
    /// Hub-stored optional display name; `null` when absent.
    pub name: Option<String>,
    #[serde(default)]
    pub roles: Vec<String>,
    /// Latest accepted resource sample and Hub-computed freshness; never full history.
    #[serde(default)]
    pub metrics: WorkerMetricsSummary,
}

impl SnapshotWorker {
    /// Approved and unrevoked, regardless of connectivity.
    pub fn is_schedulable(&self) -> bool {
        !self.revoked && self.approval == WorkerApprovalStatus::Approved
    }

    /// Whether this Worker may receive new work right now: schedulable and online.
    pub fn may_receive_work(&self) -> bool {
        self.online && self.is_schedulable()
    }
}

/// Bounded read model of one Task, its claim, derived Round aggregates, and activity count.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotTaskSummary {
    pub id: TaskId,
    pub parent_task_id: Option<TaskId>,
    pub root_task_id: TaskId,
    pub depth: u8,
    pub source_task_id: Option<TaskId>,
    #[serde(default)]
    pub dependencies: Vec<crate::Dependency>,
    /// Dependencies that are not `finished`, so the reason a Task is still `held` is visible.
    #[serde(default)]
    pub blocked_by: Vec<BlockingDependency>,
    pub space_id: SpaceId,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trigger_at_ms: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repeat_every_seconds: Option<i64>,
    #[serde(flatten)]
    pub state: crate::TaskState,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    /// The Hub's once-written archival stamp; `null` before the maintenance sweep archives
    /// a terminal Task. Archival is a lifecycle attribute, never an extra status.
    pub archived_at_ms: Option<i64>,
    /// Claim summary; all three are `null` while the Task is unclaimed.
    pub claimed_worker_id: Option<WorkerId>,
    pub slot_id: Option<SlotId>,
    pub executor_kind: Option<ExecutorKind>,
    /// When confirmed Finish released the claim; `null` while it is retained.
    #[serde(default)]
    pub claim_released_at_ms: Option<i64>,
    /// Whether the claiming Worker's current connection is live; connectivity is exposed
    /// separately from the last confirmed lifecycle state.
    #[serde(default)]
    pub worker_online: bool,
    /// Whether the current connection proves a usable live native control channel.
    #[serde(default)]
    pub control_available: bool,
    /// The Worker's cancellation answer; `null` until one is reported.
    pub cancel_state: Option<CancelState>,
    /// Derived Round aggregates from durable Rounds; never a stored Task-level Progress.
    #[serde(default)]
    pub rounds: RoundStats,
    /// Number of stored Activity items; the Snapshot never carries item bodies or Results.
    #[serde(default)]
    pub activity_count: u64,
    pub subtree: SubtreeCounts,
}

/// Consistent cluster-wide read model returned by `GET /v1/snapshot`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalSnapshot {
    pub schema_version: String,
    pub generated_at_ms: i64,
    pub tasks_truncated: bool,
    pub total_tasks: u64,
    pub workers: Vec<SnapshotWorker>,
    pub tasks: Vec<SnapshotTaskSummary>,
}

/// One invalidation hint on the Hub SSE event stream.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubEventEnvelope {
    pub kind: String,
    pub created_at_ms: i64,
    pub payload: Value,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> SnapshotWorker {
        SnapshotWorker {
            worker_id: WorkerId::new("0000000000000000"),
            online: true,
            revoked: false,
            approval: WorkerApprovalStatus::Approved,
            permission_tier: PermissionTier::Worker,
            last_seen_at_ms: None,
            active_tasks: 1,
            inventory: Some(WorkerInventory {
                slots: 4,
                capabilities: vec!["docker".into(), "gone".into()],
                executors: vec![ExecutorKind::Claude.into()],
            }),
            unknown_capabilities: vec!["gone".into()],
            name: Some("builder".into()),
            roles: vec!["gpu".into()],
            metrics: WorkerMetricsSummary::default(),
        }
    }

    #[test]
    fn snapshot_workers_carry_inventory_attributes_and_unknown_capabilities() {
        let snapshot = GlobalSnapshot {
            schema_version: crate::SNAPSHOT_SCHEMA_VERSION.to_string(),
            generated_at_ms: 1_764_070_000_500,
            tasks_truncated: false,
            total_tasks: 0,
            workers: vec![worker()],
            tasks: Vec::new(),
        };
        let value = serde_json::to_value(&snapshot).unwrap();
        assert_eq!(value["schemaVersion"], crate::SNAPSHOT_SCHEMA_VERSION);
        assert_eq!(value["workers"][0]["approval"], "approved");
        assert_eq!(value["workers"][0]["permissionTier"], "worker");
        assert_eq!(value["workers"][0]["activeTasks"], 1);
        assert_eq!(value["workers"][0]["inventory"]["slots"], 4);
        assert_eq!(value["workers"][0]["unknownCapabilities"][0], "gone");
        assert_eq!(value["workers"][0]["name"], "builder");
        assert_eq!(value["workers"][0]["roles"][0], "gpu");
        let decoded: GlobalSnapshot = serde_json::from_value(value).unwrap();
        assert!(decoded.tasks.is_empty());
        assert!(decoded.workers[0].may_receive_work());
    }

    #[test]
    fn task_summary_carries_claim_rounds_and_activity_count_not_bodies() {
        let summary = SnapshotTaskSummary {
            id: TaskId::new("task_1"),
            parent_task_id: None,
            root_task_id: TaskId::new("task_1"),
            depth: 1,
            source_task_id: None,
            dependencies: Vec::new(),
            blocked_by: Vec::new(),
            space_id: SpaceId::new("general"),
            trigger_at_ms: None,
            repeat_every_seconds: None,
            title: "t".into(),
            state: crate::TaskState::Execution(crate::TaskStatus::Running),
            created_at_ms: 1,
            updated_at_ms: 2,
            finished_at_ms: None,
            archived_at_ms: None,
            claimed_worker_id: Some(WorkerId::new("0000000000000000")),
            slot_id: Some(SlotId::new("slot-1")),
            executor_kind: Some(ExecutorKind::Claude),
            claim_released_at_ms: None,
            worker_online: true,
            control_available: true,
            cancel_state: Some(CancelState::Uncertain),
            rounds: RoundStats {
                current: Some(2),
                observed: 2,
                settled: 1,
                completed_steps: 3,
                known_steps: 5,
                active_ms: 60_000,
                usage: None,
            },
            activity_count: 3,
            subtree: SubtreeCounts::default(),
        };
        let value = serde_json::to_value(&summary).unwrap();
        assert_eq!(value["claimedWorkerId"], "0000000000000000");
        assert_eq!(value["slotId"], "slot-1");
        assert_eq!(value["executorKind"], "claude");
        assert_eq!(value["cancelState"], "uncertain");
        assert_eq!(value["activityCount"], 3);
        assert_eq!(value["rounds"]["current"], 2);
        assert_eq!(value["workerOnline"], true);
        assert_eq!(value["controlAvailable"], true);
        assert!(value.get("progressSummary").is_none());
        assert!(value["archivedAtMs"].is_null());
    }

    #[test]
    fn event_envelope_carries_kind_payload_and_camel_case_keys() {
        let event = HubEventEnvelope {
            kind: "task.deliverable".into(),
            created_at_ms: 1_764_070_000_900,
            payload: serde_json::json!({ "taskId": "task_01" }),
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["createdAtMs"], 1_764_070_000_900_i64);
        assert_eq!(value["payload"]["taskId"], "task_01");
        assert_eq!(
            serde_json::from_value::<HubEventEnvelope>(value).unwrap(),
            event
        );
    }
}
