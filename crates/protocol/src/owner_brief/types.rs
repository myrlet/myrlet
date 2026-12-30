//! Wire DTOs for the compact cross-Space Owner brief.

use serde::{Deserialize, Serialize};

use crate::chat::{MessageSenderKind, SpaceMessage};
use crate::id::{SlotId, SpaceId, TaskId, WorkerId};
use crate::inbox::InboxChoice;
use crate::task::TaskStatus;
use crate::trust::{PermissionTier, WorkerApprovalStatus};

/// One compact, cross-Space operational snapshot for an Owner Agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBrief {
    pub generated_at_ms: i64,
    /// Whether the Global Snapshot omitted older Task summaries past its page bound.
    pub tasks_truncated: bool,
    pub total_tasks: u64,
    pub workers: OwnerBriefWorkers,
    pub spaces: Vec<OwnerBriefSpace>,
    pub pending_inbox_decisions: Vec<OwnerBriefInboxDecision>,
    /// Whether older Inbox history or pending decisions were omitted by the scan bounds.
    pub pending_inbox_decisions_truncated: bool,
    /// Opaque Inbox cursor to pass as `inboxCursor`/`--inbox-cursor` to continue scanning.
    pub pending_inbox_decisions_next_cursor: Option<String>,
    pub recent_owner_mentions: Vec<OwnerBriefOwnerMention>,
    /// Whether older Space Chat history was omitted by the bounded mention scan.
    pub recent_owner_mentions_truncated: bool,
    /// Opaque cursor to pass as `mentionsCursor`/`--mentions-cursor` to continue the scan.
    pub recent_owner_mentions_next_cursor: Option<String>,
}

/// Workers split by live connectivity.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefWorkers {
    pub online: Vec<OwnerBriefWorker>,
    pub offline: Vec<OwnerBriefWorker>,
}

/// One Worker with its reported slot count and current claim usage.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefWorker {
    pub worker_id: WorkerId,
    pub name: Option<String>,
    pub permission_tier: PermissionTier,
    pub approval: WorkerApprovalStatus,
    pub draining: bool,
    /// Latest reported inventory slots; `null` when the Worker never reported one.
    pub slots: Option<u16>,
    /// Tasks this Worker currently claims.
    pub active_tasks: u64,
    /// `slots - activeTasks` clamped at zero; `null` without a reported inventory.
    pub available_slots: Option<u16>,
    pub last_seen_at_ms: Option<i64>,
}

/// One Space with its grouped operational Tasks and coordinator Document pointers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefSpace {
    pub id: SpaceId,
    pub name: String,
    pub documents: OwnerBriefDocuments,
    pub tasks: OwnerBriefSpaceTasks,
}

/// Pointers to the two per-Space coordinator Documents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefDocuments {
    pub memory: OwnerBriefDocumentPointer,
    pub board: OwnerBriefDocumentPointer,
}

/// Revision pointer to one coordinator Document; reading it is a separate bounded read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefDocumentPointer {
    pub id: String,
    pub revision: u64,
    pub updated_at_ms: Option<i64>,
}

/// Execution Tasks grouped by their operational state within one Space.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefSpaceTasks {
    /// `starting`, `running`, and `closing` Tasks.
    pub active: Vec<OwnerBriefTask>,
    pub queued: Vec<OwnerBriefTask>,
    pub held: Vec<OwnerBriefTask>,
    pub idle: Vec<OwnerBriefTask>,
    pub failed: Vec<OwnerBriefTask>,
}

/// One bounded operational Task summary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefTask {
    pub id: TaskId,
    pub title: String,
    pub status: TaskStatus,
    pub updated_at_ms: i64,
    pub claimed_worker_id: Option<WorkerId>,
    pub slot_id: Option<SlotId>,
}

/// One unresolved Inbox decision request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefInboxDecision {
    pub id: String,
    pub task_id: TaskId,
    /// Absent when the Task was outside the bounded global Snapshot.
    pub space_id: Option<SpaceId>,
    pub created_at_ms: i64,
    pub markdown: String,
    pub choices: Vec<InboxChoice>,
}

/// One recent Space Chat message that explicitly mentions `@owner` or `@admin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OwnerBriefOwnerMention {
    pub id: String,
    pub space_id: SpaceId,
    pub sender_kind: MessageSenderKind,
    pub sender_worker_id: Option<WorkerId>,
    pub task_id: Option<TaskId>,
    pub markdown: String,
    pub mentions: Vec<String>,
    pub in_inbox: bool,
    pub created_at_ms: i64,
}

impl From<&SpaceMessage> for OwnerBriefOwnerMention {
    fn from(message: &SpaceMessage) -> Self {
        Self {
            id: message.id.clone(),
            space_id: message.space_id.clone(),
            sender_kind: message.sender_kind,
            sender_worker_id: message.sender_worker_id.clone(),
            task_id: message.task_id.clone(),
            markdown: message.markdown.clone(),
            mentions: message.mentions.clone(),
            in_inbox: message.in_inbox,
            created_at_ms: message.created_at_ms,
        }
    }
}
