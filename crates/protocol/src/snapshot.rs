//! Global Snapshot and Hub event stream wire DTOs (`GET /v1/snapshot`, SSE).

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::id::{SlotId, SpaceId, TaskId, WorkerId};
use crate::inventory::ExecutorKind;
use crate::inventory::WorkerInventory;
use crate::metrics::WorkerMetricsSummary;
use crate::role::RoleName;
use crate::round::RoundStats;
use crate::task::{BlockingDependency, CancelState, SubtreeCounts, TaskPriority, TaskStatus};
use crate::trust::{PermissionTier, WorkerApprovalStatus};

/// One Worker as it appears in the Global Snapshot and the Worker list.
///
/// The Snapshot is a bounded, potentially stale read model for observation and
/// presentation; it is not an authority for concurrency control. It carries the reported
/// scheduling inventory, the Hub-stored `name`, and the derived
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
    /// Hub-stored operational switch: while `true` this Worker claims no new Tasks.
    pub draining: bool,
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
    /// Latest accepted resource sample and Hub-computed freshness; never full history.
    #[serde(default)]
    pub metrics: WorkerMetricsSummary,
}

impl SnapshotWorker {
    /// Approved, unrevoked, and not draining, regardless of connectivity.
    pub fn is_schedulable(&self) -> bool {
        !self.revoked && self.approval == WorkerApprovalStatus::Approved && !self.draining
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
    /// Claim ordering priority, always present on a summary.
    #[serde(default)]
    pub priority: TaskPriority,
    /// Resolved submit-time Role name; `null` when the Task had no Role.
    #[serde(default)]
    pub role: Option<RoleName>,
    pub title: String,
    pub status: TaskStatus,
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
    pub generated_at_ms: i64,
    pub tasks_truncated: bool,
    pub total_tasks: u64,
    pub workers: Vec<SnapshotWorker>,
    pub tasks: Vec<SnapshotTaskSummary>,
}

/// One invalidation hint produced by the store or Hub.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubEventEnvelope {
    pub kind: String,
    pub created_at_ms: i64,
    pub payload: Value,
}

/// Wire kind of the explicit resynchronization hint on the Hub event stream.
pub const EVENT_RESYNC_REQUIRED: &str = "resyncRequired";

/// One positioned event delivered on the Hub SSE event stream.
///
/// `event_seq` increases monotonically within one Hub process; `epoch_id` changes whenever
/// the Hub restarts, so a client can tell a replay cursor apart from a new stream epoch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HubStreamEvent {
    pub kind: String,
    pub created_at_ms: i64,
    pub payload: Value,
    pub event_seq: u64,
    pub epoch_id: String,
}

impl HubStreamEvent {
    /// Wrap one event with its stream position.
    pub fn new(envelope: HubEventEnvelope, event_seq: u64, epoch_id: String) -> Self {
        Self {
            kind: envelope.kind,
            created_at_ms: envelope.created_at_ms,
            payload: envelope.payload,
            event_seq,
            epoch_id,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn worker() -> SnapshotWorker {
        SnapshotWorker {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            online: true,
            revoked: false,
            approval: WorkerApprovalStatus::Approved,
            permission_tier: PermissionTier::Worker,
            draining: false,
            last_seen_at_ms: None,
            active_tasks: 1,
            inventory: Some(WorkerInventory {
                slots: 4,
                capabilities: vec!["docker".into(), "gone".into()],
                executors: vec![ExecutorKind::Claude.into()],
                os_family: None,
            }),
            unknown_capabilities: vec!["gone".into()],
            name: Some("builder".into()),
            metrics: WorkerMetricsSummary::default(),
        }
    }

    #[test]
    fn snapshot_workers_carry_inventory_attributes_and_unknown_capabilities() {
        let snapshot = GlobalSnapshot {
            generated_at_ms: 1_764_070_000_500,
            tasks_truncated: false,
            total_tasks: 0,
            workers: vec![worker()],
            tasks: Vec::new(),
        };
        let value = serde_json::to_value(&snapshot).unwrap();
        assert!(
            value.get("schemaVersion").is_none(),
            "the snapshot carries no independent schema version"
        );
        assert_eq!(value["workers"][0]["approval"], "approved");
        assert_eq!(value["workers"][0]["permissionTier"], "worker");
        assert_eq!(value["workers"][0]["draining"], false);
        assert_eq!(value["workers"][0]["activeTasks"], 1);
        assert_eq!(value["workers"][0]["inventory"]["slots"], 4);
        assert_eq!(value["workers"][0]["unknownCapabilities"][0], "gone");
        assert_eq!(value["workers"][0]["name"], "builder");
        let decoded: GlobalSnapshot = serde_json::from_value(value).unwrap();
        assert!(decoded.tasks.is_empty());
        assert!(decoded.workers[0].may_receive_work());
    }

    fn task_summary() -> SnapshotTaskSummary {
        SnapshotTaskSummary {
            id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            parent_task_id: None,
            root_task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            depth: 1,
            source_task_id: None,
            dependencies: Vec::new(),
            blocked_by: Vec::new(),
            space_id: SpaceId::new("general"),
            priority: crate::TaskPriority::Normal,
            role: Some(RoleName::new("reviewer").unwrap()),
            title: "t".into(),
            status: TaskStatus::Running,
            created_at_ms: 1,
            updated_at_ms: 2,
            finished_at_ms: None,
            archived_at_ms: None,
            claimed_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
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
                settled_received_at_ms: Some(1_764_070_001_000),
                completed_steps: 3,
                known_steps: 5,
                active_ms: 60_000,
                usage: None,
            },
            activity_count: 3,
            subtree: SubtreeCounts::default(),
        }
    }

    #[test]
    fn task_summary_carries_claim_rounds_and_activity_count_not_bodies() {
        let summary = task_summary();
        let value = serde_json::to_value(&summary).unwrap();
        assert_eq!(value["claimedWorkerId"], "0000000000000000");
        assert_eq!(value["slotId"], "slot-1");
        assert_eq!(value["executorKind"], "claude");
        assert_eq!(value["role"], "reviewer");
        assert_eq!(value["cancelState"], "uncertain");
        assert_eq!(value["activityCount"], 3);
        assert_eq!(value["rounds"]["current"], 2);
        assert_eq!(value["rounds"]["settledReceivedAtMs"], 1_764_070_001_000i64);
        assert_eq!(value["workerOnline"], true);
        assert_eq!(value["controlAvailable"], true);
        assert!(value.get("progressSummary").is_none());
        assert!(value["archivedAtMs"].is_null());
    }

    #[test]
    fn task_summary_accepts_a_payload_omitting_role_as_null() {
        let mut value = serde_json::to_value(task_summary()).unwrap();
        value.as_object_mut().unwrap().remove("role");
        let decoded: SnapshotTaskSummary = serde_json::from_value(value).unwrap();
        assert_eq!(decoded.role, None);
        assert!(serde_json::to_value(&decoded).unwrap()["role"].is_null());
    }

    #[test]
    fn event_envelope_carries_kind_payload_and_camel_case_keys() {
        let event = HubEventEnvelope {
            kind: "task.deliverable".into(),
            created_at_ms: 1_764_070_000_900,
            payload: serde_json::json!({ "taskId": "ABCDEFGHJKMNPQRS" }),
        };
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["createdAtMs"], 1_764_070_000_900_i64);
        assert_eq!(value["payload"]["taskId"], "ABCDEFGHJKMNPQRS");
        assert_eq!(
            serde_json::from_value::<HubEventEnvelope>(value).unwrap(),
            event
        );
    }

    #[test]
    fn stream_event_adds_event_seq_and_epoch_id_to_the_wire_shape() {
        let event = HubStreamEvent::new(
            HubEventEnvelope {
                kind: "task.updated".into(),
                created_at_ms: 1_764_070_000_900,
                payload: serde_json::json!({ "taskId": "ABCDEFGHJKMNPQRS" }),
            },
            7,
            "epoch-1".into(),
        );
        let value = serde_json::to_value(&event).unwrap();
        assert_eq!(value["kind"], "task.updated");
        assert_eq!(value["createdAtMs"], 1_764_070_000_900_i64);
        assert_eq!(value["eventSeq"], 7);
        assert_eq!(value["epochId"], "epoch-1");
        assert_eq!(
            serde_json::from_value::<HubStreamEvent>(value).unwrap(),
            event
        );
    }
}
