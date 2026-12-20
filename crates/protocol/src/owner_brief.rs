//! Compact cross-Space operational brief for Owner Agents.
//!
//! The brief is a pure projection over existing read models: the Global Snapshot
//! (Workers and bounded Task summaries), the Space catalog, Coordinator Document
//! pointers, bounded Space Chat pages, and Inbox pages. It adds no state and no storage.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::attention::mentions_owner_or_admin;
use crate::chat::{MessageSenderKind, SpaceMessage};
use crate::document::{Document, DocumentSlot};
use crate::id::{SlotId, SpaceId, TaskId, WorkerId};
use crate::inbox::{InboxChoice, InboxMessage};
use crate::snapshot::{GlobalSnapshot, SnapshotTaskSummary};
use crate::space::Space;
use crate::task::{TaskState, TaskStatus};
use crate::trust::{PermissionTier, WorkerApprovalStatus};

/// Maximum recent `@owner`/`@admin` Space Chat messages carried by one brief.
pub const OWNER_BRIEF_RECENT_MENTION_LIMIT: usize = 20;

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
    pub recent_owner_mentions: Vec<OwnerBriefOwnerMention>,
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

/// Project one Owner brief from read-model values already loaded by the caller.
pub fn build_owner_brief(
    generated_at_ms: i64,
    snapshot: &GlobalSnapshot,
    spaces: &[Space],
    documents: &[Document],
    space_messages: &[SpaceMessage],
    inbox_messages: &[InboxMessage],
) -> OwnerBrief {
    let mut workers = OwnerBriefWorkers::default();
    for worker in &snapshot.workers {
        let slots = worker.inventory.as_ref().map(|inventory| inventory.slots);
        let available_slots = slots.map(|slots| {
            let active = u16::try_from(worker.active_tasks).unwrap_or(u16::MAX);
            slots.saturating_sub(active)
        });
        let item = OwnerBriefWorker {
            worker_id: worker.worker_id.clone(),
            name: worker.name.clone(),
            permission_tier: worker.permission_tier,
            approval: worker.approval,
            draining: worker.draining,
            slots,
            active_tasks: worker.active_tasks,
            available_slots,
            last_seen_at_ms: worker.last_seen_at_ms,
        };
        if worker.online {
            workers.online.push(item);
        } else {
            workers.offline.push(item);
        }
    }
    workers
        .online
        .sort_by(|left, right| left.worker_id.as_str().cmp(right.worker_id.as_str()));
    workers
        .offline
        .sort_by(|left, right| left.worker_id.as_str().cmp(right.worker_id.as_str()));

    let mut task_spaces: HashMap<TaskId, SpaceId> = HashMap::new();
    let mut space_tasks: HashMap<SpaceId, OwnerBriefSpaceTasks> = HashMap::new();
    for task in &snapshot.tasks {
        task_spaces.insert(task.id.clone(), task.space_id.clone());
        let TaskState::Execution(status) = task.state else {
            continue;
        };
        let group = space_tasks.entry(task.space_id.clone()).or_default();
        match status {
            TaskStatus::Starting | TaskStatus::Running | TaskStatus::Closing => {
                group.active.push(owner_brief_task(task, status))
            }
            TaskStatus::Queued => group.queued.push(owner_brief_task(task, status)),
            TaskStatus::Held => group.held.push(owner_brief_task(task, status)),
            TaskStatus::Idle => group.idle.push(owner_brief_task(task, status)),
            TaskStatus::Failed => group.failed.push(owner_brief_task(task, status)),
            TaskStatus::Draft | TaskStatus::Finished | TaskStatus::Cancelled => {}
        }
    }
    for group in space_tasks.values_mut() {
        sort_tasks(&mut group.active);
        sort_tasks(&mut group.queued);
        sort_tasks(&mut group.held);
        sort_tasks(&mut group.idle);
        sort_tasks(&mut group.failed);
    }

    let documents: HashMap<&str, &Document> = documents
        .iter()
        .map(|document| (document.id.as_str(), document))
        .collect();
    let spaces = spaces
        .iter()
        .map(|space| {
            let memory_id = DocumentSlot::SpaceMemory(space.id.clone()).id();
            let board_id = DocumentSlot::SpaceBoard(space.id.clone()).id();
            OwnerBriefSpace {
                id: space.id.clone(),
                name: space.name.clone(),
                documents: OwnerBriefDocuments {
                    memory: document_pointer(&memory_id, &documents),
                    board: document_pointer(&board_id, &documents),
                },
                tasks: space_tasks.remove(&space.id).unwrap_or_default(),
            }
        })
        .collect();

    let mut pending_inbox_decisions: Vec<OwnerBriefInboxDecision> = inbox_messages
        .iter()
        .filter(|message| message.is_decision_pending())
        .map(|message| OwnerBriefInboxDecision {
            id: message.id.clone(),
            task_id: message.task_id.clone(),
            space_id: task_spaces.get(&message.task_id).cloned(),
            created_at_ms: message.created_at_ms,
            markdown: message.markdown.clone(),
            choices: message
                .decision
                .as_ref()
                .map(|decision| decision.choices.clone())
                .unwrap_or_default(),
        })
        .collect();
    pending_inbox_decisions.sort_by(|left, right| {
        right
            .created_at_ms
            .cmp(&left.created_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });

    let mut recent_owner_mentions: Vec<OwnerBriefOwnerMention> = space_messages
        .iter()
        .filter(|message| mentions_owner_or_admin(message))
        .map(|message| OwnerBriefOwnerMention {
            id: message.id.clone(),
            space_id: message.space_id.clone(),
            sender_kind: message.sender_kind,
            sender_worker_id: message.sender_worker_id.clone(),
            task_id: message.task_id.clone(),
            markdown: message.markdown.clone(),
            mentions: message.mentions.clone(),
            in_inbox: message.in_inbox,
            created_at_ms: message.created_at_ms,
        })
        .collect();
    recent_owner_mentions.sort_by(|left, right| {
        right
            .created_at_ms
            .cmp(&left.created_at_ms)
            .then_with(|| right.id.cmp(&left.id))
    });
    recent_owner_mentions.truncate(OWNER_BRIEF_RECENT_MENTION_LIMIT);

    OwnerBrief {
        generated_at_ms,
        tasks_truncated: snapshot.tasks_truncated,
        total_tasks: snapshot.total_tasks,
        workers,
        spaces,
        pending_inbox_decisions,
        recent_owner_mentions,
    }
}

fn owner_brief_task(task: &SnapshotTaskSummary, status: TaskStatus) -> OwnerBriefTask {
    OwnerBriefTask {
        id: task.id.clone(),
        title: task.title.clone(),
        status,
        updated_at_ms: task.updated_at_ms,
        claimed_worker_id: task.claimed_worker_id.clone(),
        slot_id: task.slot_id.clone(),
    }
}

fn sort_tasks(tasks: &mut [OwnerBriefTask]) {
    tasks.sort_by(|left, right| {
        right
            .updated_at_ms
            .cmp(&left.updated_at_ms)
            .then_with(|| left.id.as_str().cmp(right.id.as_str()))
    });
}

fn document_pointer(id: &str, documents: &HashMap<&str, &Document>) -> OwnerBriefDocumentPointer {
    match documents.get(id) {
        Some(document) => OwnerBriefDocumentPointer {
            id: document.id.clone(),
            revision: document.revision,
            updated_at_ms: document.updated_at_ms,
        },
        None => OwnerBriefDocumentPointer {
            id: id.to_owned(),
            revision: 0,
            updated_at_ms: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document::DocumentAuthor;
    use crate::inbox::InboxDecision;
    use crate::inventory::{ExecutorInventory, WorkerInventory};
    use crate::snapshot::SnapshotWorker;

    fn worker(id: &str, online: bool, slots: Option<u16>, active: u64) -> SnapshotWorker {
        SnapshotWorker {
            worker_id: WorkerId::new(id).unwrap(),
            online,
            revoked: false,
            approval: WorkerApprovalStatus::Approved,
            permission_tier: PermissionTier::Owner,
            draining: false,
            last_seen_at_ms: Some(10),
            active_tasks: active,
            inventory: slots.map(|slots| WorkerInventory {
                slots,
                capabilities: Vec::new(),
                executors: vec![ExecutorInventory::from(
                    crate::inventory::ExecutorKind::Claude,
                )],
                os_family: None,
            }),
            unknown_capabilities: Vec::new(),
            name: Some(format!("worker-{id}")),
            metrics: Default::default(),
        }
    }

    fn summary(id: &str, space: &str, state: TaskState, updated_at_ms: i64) -> SnapshotTaskSummary {
        SnapshotTaskSummary {
            id: TaskId::new(id).unwrap(),
            parent_task_id: None,
            root_task_id: TaskId::new(id).unwrap(),
            depth: 0,
            source_task_id: None,
            dependencies: Vec::new(),
            blocked_by: Vec::new(),
            space_id: SpaceId::new(space),
            priority: crate::TaskPriority::Normal,
            title: format!("Task {id}"),
            state,
            created_at_ms: 1,
            updated_at_ms,
            finished_at_ms: None,
            archived_at_ms: None,
            claimed_worker_id: None,
            slot_id: None,
            executor_kind: None,
            claim_released_at_ms: None,
            worker_online: false,
            control_available: false,
            cancel_state: None,
            rounds: Default::default(),
            activity_count: 0,
            subtree: Default::default(),
        }
    }

    fn message(id: &str, space: &str, mentions: &[&str], created_at_ms: i64) -> SpaceMessage {
        SpaceMessage {
            id: id.to_owned(),
            space_id: SpaceId::new(space),
            sender_kind: MessageSenderKind::Task,
            sender_worker_id: Some(WorkerId::new("0000000000000001").unwrap()),
            task_id: Some(TaskId::new("0000000000000002").unwrap()),
            markdown: "note".into(),
            created_at_ms,
            decision: None,
            answer: None,
            withdrawn_at_ms: None,
            mentions: mentions.iter().map(|value| (*value).to_owned()).collect(),
            deliveries: Vec::new(),
            in_inbox: false,
            visibility: crate::chat::MessageVisibility::Space,
        }
    }

    fn decision_message(
        id: &str,
        task_id: &str,
        created_at_ms: i64,
        pending: bool,
    ) -> InboxMessage {
        InboxMessage {
            id: id.to_owned(),
            sender_worker_id: WorkerId::new("0000000000000001").unwrap(),
            task_id: TaskId::new(task_id).unwrap(),
            markdown: "choose".into(),
            created_at_ms,
            read_at_ms: None,
            decision: Some(InboxDecision {
                choices: vec![InboxChoice {
                    id: "go".into(),
                    label: "Go".into(),
                }],
            }),
            answer: None,
            withdrawn_at_ms: (!pending).then_some(created_at_ms + 1),
        }
    }

    #[test]
    fn projects_workers_tasks_documents_decisions_and_mentions() {
        let snapshot = GlobalSnapshot {
            generated_at_ms: 100,
            tasks_truncated: true,
            total_tasks: 9,
            workers: vec![
                worker("0000000000000002", false, Some(4), 0),
                worker("0000000000000001", true, Some(4), 1),
            ],
            tasks: vec![
                summary(
                    "0000000000000011",
                    "ops",
                    TaskState::Execution(TaskStatus::Running),
                    50,
                ),
                summary(
                    "0000000000000012",
                    "ops",
                    TaskState::Execution(TaskStatus::Queued),
                    40,
                ),
                summary(
                    "0000000000000013",
                    "ops",
                    TaskState::Execution(TaskStatus::Held),
                    30,
                ),
                summary(
                    "0000000000000014",
                    "ops",
                    TaskState::Execution(TaskStatus::Idle),
                    20,
                ),
                summary(
                    "0000000000000015",
                    "ops",
                    TaskState::Execution(TaskStatus::Failed),
                    10,
                ),
                summary(
                    "0000000000000016",
                    "ops",
                    TaskState::Execution(TaskStatus::Finished),
                    5,
                ),
                summary(
                    "0000000000000017",
                    "ops",
                    TaskState::Coordination(crate::CoordinationState::Active),
                    5,
                ),
            ],
        };
        let spaces = vec![
            Space {
                id: SpaceId::new("general"),
                name: "General".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            },
            Space {
                id: SpaceId::new("ops"),
                name: "Operations".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            },
        ];
        let documents = vec![Document {
            id: "space:ops:board".into(),
            space_id: Some(SpaceId::new("ops")),
            markdown: "# Board".into(),
            revision: 3,
            updated_by: Some(DocumentAuthor::Admin),
            updated_at_ms: Some(99),
        }];
        let messages = vec![
            message(
                "msg_00000000000000000000000000000001",
                "general",
                &["owner"],
                10,
            ),
            message("msg_00000000000000000000000000000002", "general", &[], 30),
            message(
                "msg_00000000000000000000000000000003",
                "ops",
                &["admin"],
                20,
            ),
        ];
        let inbox = vec![
            decision_message(
                "msg_00000000000000000000000000000004",
                "0000000000000011",
                40,
                true,
            ),
            decision_message(
                "msg_00000000000000000000000000000005",
                "0000000000000012",
                60,
                true,
            ),
            decision_message(
                "msg_00000000000000000000000000000006",
                "0000000000000013",
                70,
                false,
            ),
        ];

        let brief = build_owner_brief(123, &snapshot, &spaces, &documents, &messages, &inbox);
        assert_eq!(brief.generated_at_ms, 123);
        assert!(brief.tasks_truncated);
        assert_eq!(brief.total_tasks, 9);
        assert_eq!(brief.workers.online.len(), 1);
        assert_eq!(
            brief.workers.online[0].worker_id.as_str(),
            "0000000000000001"
        );
        assert_eq!(brief.workers.online[0].slots, Some(4));
        assert_eq!(brief.workers.online[0].available_slots, Some(3));
        assert_eq!(brief.workers.offline.len(), 1);
        assert_eq!(
            brief.workers.offline[0].worker_id.as_str(),
            "0000000000000002"
        );

        assert_eq!(brief.spaces.len(), 2);
        let general = &brief.spaces[0];
        assert_eq!(general.id, SpaceId::new("general"));
        assert_eq!(general.documents.memory.id, "space:general:memory");
        assert_eq!(general.documents.memory.revision, 0);
        assert_eq!(general.documents.memory.updated_at_ms, None);
        let ops = &brief.spaces[1];
        assert_eq!(ops.documents.board.id, "space:ops:board");
        assert_eq!(ops.documents.board.revision, 3);
        assert_eq!(ops.documents.board.updated_at_ms, Some(99));
        assert_eq!(ops.documents.memory.id, "space:ops:memory");
        assert_eq!(ops.tasks.active.len(), 1);
        assert_eq!(ops.tasks.queued.len(), 1);
        assert_eq!(ops.tasks.held.len(), 1);
        assert_eq!(ops.tasks.idle.len(), 1);
        assert_eq!(ops.tasks.failed.len(), 1);
        assert_eq!(ops.tasks.active[0].status, TaskStatus::Running);

        assert_eq!(brief.pending_inbox_decisions.len(), 2);
        assert_eq!(brief.pending_inbox_decisions[0].created_at_ms, 60);
        assert_eq!(
            brief.pending_inbox_decisions[0].space_id,
            Some(SpaceId::new("ops"))
        );
        assert_eq!(brief.pending_inbox_decisions[0].choices[0].id, "go");
        assert_eq!(brief.recent_owner_mentions.len(), 2);
        assert_eq!(brief.recent_owner_mentions[0].created_at_ms, 20);
        assert_eq!(brief.recent_owner_mentions[1].created_at_ms, 10);
    }

    #[test]
    fn recent_mentions_are_bounded_and_wire_keys_are_camel_case() {
        let snapshot = GlobalSnapshot {
            generated_at_ms: 1,
            tasks_truncated: false,
            total_tasks: 0,
            workers: Vec::new(),
            tasks: Vec::new(),
        };
        let messages: Vec<SpaceMessage> = (0..25)
            .map(|index| message(&format!("msg_{index:032}"), "general", &["owner"], index))
            .collect();
        let brief = build_owner_brief(
            1,
            &snapshot,
            &[Space {
                id: SpaceId::new("general"),
                name: "General".into(),
                created_at_ms: 1,
                updated_at_ms: 1,
            }],
            &[],
            &messages,
            &[],
        );
        assert_eq!(
            brief.recent_owner_mentions.len(),
            OWNER_BRIEF_RECENT_MENTION_LIMIT
        );
        assert_eq!(brief.recent_owner_mentions[0].created_at_ms, 24);
        let value = serde_json::to_value(&brief).unwrap();
        for key in [
            "generatedAtMs",
            "tasksTruncated",
            "totalTasks",
            "pendingInboxDecisions",
            "recentOwnerMentions",
        ] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
        assert_eq!(
            value["spaces"][0]["documents"]["board"]["id"],
            "space:general:board"
        );
    }
}
