//! Hub HTTP DTOs for Worker-facing surfaces: claims, eligibility, and the Worker detail
//! view (`hub-api.md`).

use serde::{Deserialize, Serialize};

use crate::context::ClaimContextSnapshot;
use crate::id::{SlotId, TaskId};
use crate::inventory::ExecutorKind;
use crate::snapshot::SnapshotWorker;
use crate::task::{BlockingDependency, TaskDefinition};

/// `POST /v1/worker/claim` request: claim one `queued` Task for one local Slot.
///
/// The current connection token travels in the `Myrlet-Connection-Id` header, not the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimTaskRequest {
    pub task_id: TaskId,
    /// Optional Slot; omitted defaults to `slot-1`.
    #[serde(default = "default_slot_id")]
    pub slot_id: SlotId,
    /// Optional Executor kind; omitted, the Hub resolves the Task preference then the
    /// Worker's first configured kind.
    pub executor_kind: Option<ExecutorKind>,
    /// Optional claim-time capabilities for a pull Worker; omitted means no override.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

/// Canonical pull-Worker claim request: one explicit Task when `taskId` is present, or the
/// next highest-priority eligible queued Task when it is absent.
///
/// HTTP pull routes, both MCP servers, and the CLI share this one request shape; the
/// Store's explicit and next-specific helpers are derived from it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<TaskId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_id: Option<SlotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_kind: Option<ExecutorKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

impl ClaimRequest {
    /// The explicit claim request, or `None` when this is a claim-next request.
    pub fn explicit(&self) -> Option<ClaimTaskRequest> {
        self.task_id.clone().map(|task_id| ClaimTaskRequest {
            task_id,
            slot_id: self.slot_id.clone().unwrap_or_else(default_slot_id),
            executor_kind: self.executor_kind,
            capabilities: self.capabilities.clone(),
        })
    }

    /// The claim-next request shape.
    pub fn next(&self) -> ClaimNextRequest {
        ClaimNextRequest {
            slot_id: self.slot_id.clone(),
            executor_kind: self.executor_kind,
            capabilities: self.capabilities.clone(),
        }
    }
}

fn default_slot_id() -> SlotId {
    "slot-1".into()
}

/// `POST /v1/worker/claim-next` request (also used when `POST /v1/worker/claim` omits
/// `taskId`): claim the highest-priority eligible queued Task for this Worker.
///
/// A pull Worker with no reported inventory may supply its claim-time capabilities; `slotId`
/// defaults to `slot-1` and `executorKind` defaults to `claude` when synthesized.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ClaimNextRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_id: Option<SlotId>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_kind: Option<ExecutorKind>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capabilities: Vec<String>,
}

/// `POST /v1/worker/claim` response: the one committed claim, written onto the Task.
///
/// `context` is the scoped Prompt snapshot captured by the first committed claim
/// and returned unchanged on replay; it is never part of a Task read or the Snapshot.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimTaskResponse {
    pub task_id: TaskId,
    pub slot_id: SlotId,
    pub executor_kind: ExecutorKind,
    pub task: TaskDefinition,
    pub context: ClaimContextSnapshot,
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
    /// Online, approved, unrevoked Workers whose reported inventory has a positive
    /// configured Slot count and satisfies every `requiredCapabilities` entry. This is the
    /// configured eligibility predicate, not live free capacity.
    #[serde(default)]
    pub online_eligible_worker_count: u64,
    /// `requiredCapabilities` names that no online, approved, unrevoked Worker reports.
    /// Coverage is judged across the whole online pool, not only fully eligible Workers.
    #[serde(default)]
    pub missing_capabilities: Vec<String>,
    /// Whether any online, approved, unrevoked Worker reports the soft
    /// `preferredExecutorKind`; `null` when the Task sets no such preference.
    #[serde(default)]
    pub worker_with_preferred_executor_kind_online: Option<bool>,
    /// How long the Task has been `queued`; `null` when it is not `queued`.
    #[serde(default)]
    pub queued_for_ms: Option<u64>,
}

/// The Hub's authoritative view of one Worker on the wire.
///
/// Owner and Admin views share this shape: `worker` carries operational status, the
/// reported inventory with derived `unknownCapabilities`, the Hub-stored `name`,
/// and permission tier. `createdAtMs` and `rotatedAtMs` are administration-only and are
/// omitted when unset. `claimableTaskIds` is always serialized: empty in the Owner view,
/// and a bounded list of claimable Task IDs in the Admin view.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerDetailView {
    /// Connectivity, approval, inventory, permission tier, and `name`.
    pub worker: SnapshotWorker,
    /// Administration-only: when the Worker was enrolled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub created_at_ms: Option<i64>,
    /// Administration-only: when the credential was last rotated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rotated_at_ms: Option<i64>,
    /// Claimable Task IDs, oldest first: always serialized, empty in the Owner view and a
    /// bounded list in the Admin view.
    #[serde(default)]
    pub claimable_task_ids: Vec<TaskId>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::id::{SpaceId, WorkerId};
    use crate::trust::{PermissionTier, WorkerApprovalStatus};

    fn snapshot_worker() -> SnapshotWorker {
        SnapshotWorker {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            online: true,
            revoked: false,
            approval: WorkerApprovalStatus::Approved,
            permission_tier: PermissionTier::Worker,
            draining: false,
            last_seen_at_ms: None,
            active_tasks: 0,
            inventory: None,
            unknown_capabilities: Vec::new(),
            name: None,
            metrics: Default::default(),
        }
    }

    #[test]
    fn claim_request_uses_executor_kind_and_rejects_unknown_fields() {
        let request: ClaimTaskRequest = serde_json::from_str(
            r#"{"taskId":"ABCDEFGHJKMNPQRS","slotId":"slot-1","executorKind":"codex"}"#,
        )
        .unwrap();
        assert_eq!(request.executor_kind, Some(ExecutorKind::Codex));
        assert!(request.capabilities.is_empty());
        let defaulted: ClaimTaskRequest =
            serde_json::from_str(r#"{"taskId":"ABCDEFGHJKMNPQRS","capabilities":["shell"]}"#)
                .unwrap();
        assert_eq!(defaulted.slot_id, "slot-1".into());
        assert_eq!(defaulted.capabilities, vec!["shell".to_owned()]);
        assert!(serde_json::from_str::<ClaimTaskRequest>(
            r#"{"taskId":"t","slotId":"slot-1","unknownField":true}"#
        )
        .is_err());
    }

    #[test]
    fn claim_response_only_carries_launch_inputs() {
        let value = serde_json::to_value(ClaimTaskResponse {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            slot_id: "slot-1".into(),
            executor_kind: ExecutorKind::Claude,
            task: serde_json::from_value(serde_json::json!({"title":"test","prompt":"p"})).unwrap(),
            context: ClaimContextSnapshot {
                space_id: SpaceId::new("general"),
                worker_id: crate::id::WorkerId::new("0123456789AB0000").unwrap(),
                hub_prompt: Some("hub".into()),
                space_prompt: None,
                worker_prompt: None,
            },
        })
        .unwrap();
        assert_eq!(value["executorKind"], "claude");
        assert!(value["task"].get("deliverable").is_none());
        assert_eq!(value["context"]["spaceId"], "general");
        assert_eq!(value["context"]["hubPrompt"], "hub");
        assert!(value["context"]["spacePrompt"].is_null());
    }

    #[test]
    fn eligibility_uses_wire_names() {
        let eligibility = TaskEligibility {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            claimable: false,
            blocked_by: Vec::new(),
            diagnostics: EligibilityDiagnostics::default(),
        };
        assert_eq!(
            serde_json::to_value(&eligibility).unwrap()["taskId"],
            "ABCDEFGHJKMNPQRS"
        );
    }

    #[test]
    fn admin_worker_detail_carries_administration_fields() {
        let admin = WorkerDetailView {
            worker: snapshot_worker(),
            created_at_ms: Some(10),
            rotated_at_ms: Some(20),
            claimable_task_ids: vec![TaskId::new("ABCDEFGHJKMNPQRS").unwrap()],
        };
        let value = serde_json::to_value(&admin).unwrap();
        assert_eq!(value["worker"]["permissionTier"], "worker");
        assert!(value.get("permissionTier").is_none());
        assert_eq!(value["createdAtMs"], 10);
        assert_eq!(value["claimableTaskIds"][0], "ABCDEFGHJKMNPQRS");
        let owner = WorkerDetailView {
            worker: snapshot_worker(),
            created_at_ms: None,
            rotated_at_ms: None,
            claimable_task_ids: Vec::new(),
        };
        let value = serde_json::to_value(&owner).unwrap();
        assert_eq!(value["worker"]["permissionTier"], "worker");
        assert!(value.get("permissionTier").is_none());
        assert!(value.get("createdAtMs").is_none());
    }
}
