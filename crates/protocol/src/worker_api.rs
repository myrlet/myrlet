//! Hub HTTP DTOs for Worker-facing surfaces: claims, eligibility, the Worker detail
//! view, and the `result status` comparison (`hub-api.md`).

use serde::{Deserialize, Serialize};

use crate::id::{SlotId, TaskId};
use crate::inventory::ExecutorKind;
use crate::snapshot::SnapshotWorker;
use crate::task::{BlockingDependency, TaskRecord};
use crate::trust::PermissionTier;

/// `POST /v1/workers/claim` request: claim one `queued` Task for one local Slot.
///
/// The current connection token travels in the `Myrlet-Connection-Id` header, not the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimTaskRequest {
    pub task_id: TaskId,
    pub slot_id: SlotId,
    /// Optional Executor kind; omitted, the Hub resolves the Task preference then the
    /// Worker's first configured kind.
    pub executor_kind: Option<ExecutorKind>,
}

/// `POST /v1/workers/claim` response: the one committed claim, written onto the Task.
///
/// `workspacePrompt` is captured by the first committed claim and returned unchanged
/// on replay; it is never part of a Task read or the Snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimTaskResponse {
    pub task: TaskRecord,
    pub workspace_prompt: Option<String>,
}

/// Whether a Task may be claimed right now, and why not.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskEligibility {
    pub task_id: TaskId,
    /// `queued` Tasks with finished prerequisites and no claim are claimable.
    pub claimable: bool,
    /// Blocking prerequisite IDs with their status; empty once every one is `finished`.
    pub blocked_by: Vec<BlockingDependency>,
    /// Read-only hints that explain why a `queued` Task is not being claimed. Advisory
    /// observations over current Hub state, never a reservation or scheduling decision.
    #[serde(default)]
    pub diagnostics: EligibilityDiagnostics,
}

/// Read-only diagnostics accompanying [`TaskEligibility`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EligibilityDiagnostics {
    /// Online, approved, unrevoked Workers whose reported inventory satisfies every
    /// `requiredCapabilities` entry.
    #[serde(default)]
    pub online_eligible_worker_count: u64,
    /// `requiredCapabilities` names no online eligible Worker reports.
    #[serde(default)]
    pub missing_capabilities: Vec<String>,
    /// Whether an online eligible Worker matches the Task's soft `preferredRole`;
    /// `null` when the Task sets no such preference.
    #[serde(default)]
    pub worker_with_preferred_role_online: Option<bool>,
    /// Whether an online eligible Worker reports the soft `preferredExecutorKind`;
    /// `null` when the Task sets no such preference.
    #[serde(default)]
    pub worker_with_preferred_executor_kind_online: Option<bool>,
    /// How long the Task has been `queued`; `null` when it is not `queued`.
    #[serde(default)]
    pub queued_for_ms: Option<u64>,
}

/// The Hub's authoritative view of one Worker on the wire.
///
/// Owner and Admin views share this shape: `worker` carries operational status, the
/// reported inventory with derived `unknownCapabilities`, and the Hub-stored `name` and
/// `roles`. The administration-only fields are the stored permission tier, the credential
/// lifecycle timestamps, and the claimable Task IDs, present only in the Admin view.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerDetailView {
    /// Connectivity, approval, inventory, and `name` / `roles`.
    pub worker: SnapshotWorker,
    /// Administration-only: the stored permission tier.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission_tier: Option<PermissionTier>,
    /// Administration-only: when the Worker was enrolled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    /// Administration-only: when the credential was last rotated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_at_ms: Option<i64>,
    /// Administration-only: claimable Task IDs, oldest first. Empty in the Owner view.
    #[serde(default)]
    pub claimable_task_ids: Vec<TaskId>,
}

/// Effective status of the Worker-local result compare performed by `result status`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResultComparison {
    /// Local and Hub bytes are identical.
    Equal,
    /// Both sides have content, and it differs.
    Different,
    /// The Worker has content and the Hub has none.
    MissingRemotely,
    /// The Hub has content and the Worker has none.
    MissingLocally,
    /// Neither side has any content.
    Absent,
    /// The Hub could not be reached; nothing was compared.
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{WorkerId, WorkspaceId};
    use crate::task::{TaskDefinition, TaskStatus};
    use crate::trust::{PermissionTier, WorkerApprovalStatus};

    fn record() -> TaskRecord {
        TaskRecord {
            id: TaskId::new("task_01"),
            root_task_id: TaskId::new("task_01"),
            depth: 1,
            status: TaskStatus::Queued,
            owner_worker_id: None,
            created_at_ms: 1,
            updated_at_ms: 1,
            finished_at_ms: None,
            task: TaskDefinition {
                client_ref: None,
                parent_task_id: None,
                source_task_id: None,
                dependencies: Vec::new(),
                workspace_id: WorkspaceId::new("general"),
                tags: Vec::new(),
                title: "t".into(),
                prompt: "p".into(),
                input: None,
                expected_output: None,
                external_references: Vec::new(),
                routing: Default::default(),
                execution: Default::default(),
                metadata: Default::default(),
            },
            blocked_by: Vec::new(),
            claimed_worker_id: None,
            slot_id: None,
            executor_kind: None,
            claimed_at_ms: None,
            cancel_state: None,
            cancel_reason: None,
            result_markdown: None,
            result_sha256: None,
            result_recorded_at_ms: None,
            harness_summary: None,
            progress: None,
            activity_count: 0,
            run: None,
            subtree: Default::default(),
        }
    }

    fn snapshot_worker() -> SnapshotWorker {
        SnapshotWorker {
            worker_id: WorkerId::new("wkr_000000000000"),
            online: true,
            revoked: false,
            approval: WorkerApprovalStatus::Approved,
            permission_tier: PermissionTier::Worker,
            last_seen_at_ms: None,
            active_tasks: 0,
            inventory: None,
            unknown_capabilities: Vec::new(),
            name: None,
            roles: Vec::new(),
        }
    }

    #[test]
    fn claim_request_uses_executor_kind_and_rejects_the_removed_fields() {
        let request: ClaimTaskRequest =
            serde_json::from_str(r#"{"taskId":"task_1","slotId":"slot-1","executorKind":"codex"}"#)
                .unwrap();
        assert_eq!(request.executor_kind, Some(ExecutorKind::Codex));
        for removed in [
            r#"{"taskId":"t","slotId":"slot-1","executorId":"e"}"#,
            r#"{"taskId":"t","slotId":"slot-1","connectionEpoch":1}"#,
        ] {
            assert!(serde_json::from_str::<ClaimTaskRequest>(removed).is_err());
        }
    }

    #[test]
    fn claim_response_nests_only_the_task() {
        let value = serde_json::to_value(ClaimTaskResponse {
            task: record(),
            workspace_prompt: Some("workspace context".into()),
        })
        .unwrap();
        assert_eq!(value["task"]["status"], "queued");
        assert_eq!(value["workspacePrompt"], "workspace context");
        assert!(value.get("delivery").is_none());
        assert!(value["task"].get("version").is_none());
        assert!(value["task"].get("currentDelivery").is_none());
    }

    #[test]
    fn eligibility_and_result_comparison_use_wire_names() {
        let eligibility = TaskEligibility {
            task_id: TaskId::new("task_1"),
            claimable: false,
            blocked_by: Vec::new(),
            diagnostics: EligibilityDiagnostics::default(),
        };
        assert_eq!(
            serde_json::to_value(&eligibility).unwrap()["taskId"],
            "task_1"
        );
        assert_eq!(
            serde_json::to_value(ResultComparison::MissingRemotely).unwrap(),
            "missing_remotely"
        );
    }

    #[test]
    fn admin_worker_detail_carries_administration_fields() {
        let admin = WorkerDetailView {
            worker: snapshot_worker(),
            permission_tier: Some(PermissionTier::Owner),
            created_at_ms: Some(10),
            rotated_at_ms: Some(20),
            claimable_task_ids: vec![TaskId::new("task_1")],
        };
        let value = serde_json::to_value(&admin).unwrap();
        assert_eq!(value["permissionTier"], "owner");
        assert_eq!(value["createdAtMs"], 10);
        assert_eq!(value["claimableTaskIds"][0], "task_1");
        let owner = WorkerDetailView {
            worker: snapshot_worker(),
            permission_tier: None,
            created_at_ms: None,
            rotated_at_ms: None,
            claimable_task_ids: Vec::new(),
        };
        let value = serde_json::to_value(&owner).unwrap();
        assert!(value.get("permissionTier").is_none());
        assert!(value.get("createdAtMs").is_none());
        assert!(value.get("reportedRevision").is_none());
        assert!(value.get("appliedConfig").is_none());
    }
}
