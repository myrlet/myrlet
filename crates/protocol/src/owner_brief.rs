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
use crate::inbox::{InboxChoice, InboxCursor, InboxMessage};
use crate::snapshot::{GlobalSnapshot, SnapshotTaskSummary};
use crate::space::Space;
use crate::task::TaskStatus;
use crate::trust::{PermissionTier, WorkerApprovalStatus};

/// Maximum recent `@owner`/`@admin` Space Chat messages carried by one brief.
pub const OWNER_BRIEF_RECENT_MENTION_LIMIT: usize = 20;
/// Maximum pending unanswered Inbox decisions returned by one brief.
pub const OWNER_BRIEF_PENDING_DECISION_LIMIT: usize = 20;
/// Approximate byte budget for pending unanswered Inbox decisions returned by one brief.
pub const OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT: usize = 64 * 1024;
/// Maximum Inbox pages scanned by one brief before reporting truncation.
pub const OWNER_BRIEF_INBOX_PAGE_LIMIT: usize = 10;
/// Maximum Inbox records inspected by one brief before reporting truncation.
pub const OWNER_BRIEF_INBOX_RECORD_LIMIT: usize = 500;
/// Wall-clock budget between Inbox page reads before returning a truncated brief.
pub const OWNER_BRIEF_INBOX_TIME_BUDGET_MS: u64 = 10_000;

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

/// Progress of reading bounded newest-first Inbox pages for pending decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnerBriefInboxStep {
    /// More Inbox pages remain inside the scan budget.
    Continue,
    /// The newest-first Inbox scan is complete and not truncated.
    Done,
    /// A scan bound or repeated cursor stopped the scan early.
    Truncated,
}

/// Bounded accumulator for pending unanswered Inbox decisions over newest-first pages.
///
/// Non-pending inbox rows are discarded as each page is consumed. Every scan is bounded
/// by page count, inspected records, returned decisions, approximate bytes, and the
/// caller's elapsed-time check; a truncated scan exposes the cursor needed to continue
/// from the last inspected Inbox row.
#[derive(Debug, Default)]
pub struct OwnerBriefInboxScan {
    pending: Vec<InboxMessage>,
    pending_bytes: usize,
    scanned_records: usize,
    pages_scanned: usize,
    truncated: bool,
    next_cursor: Option<String>,
}

impl OwnerBriefInboxScan {
    pub fn new() -> Self {
        Self::default()
    }

    /// Stop before reading another page and mark the result truncated at `next_cursor`.
    pub fn stop_with_cursor(&mut self, next_cursor: Option<String>) {
        self.truncated = true;
        self.next_cursor = next_cursor;
    }

    /// Consume one newest-first Inbox page. `requested_cursor` is the cursor this page was
    /// requested with (or `None` for the newest page); `page_next_cursor` is the Hub's
    /// continuation for older rows.
    pub fn ingest_page(
        &mut self,
        requested_cursor: Option<&str>,
        messages: Vec<InboxMessage>,
        page_next_cursor: Option<String>,
    ) -> OwnerBriefInboxStep {
        if self.pages_scanned >= OWNER_BRIEF_INBOX_PAGE_LIMIT
            || self.scanned_records >= OWNER_BRIEF_INBOX_RECORD_LIMIT
        {
            self.truncated = true;
            self.next_cursor = requested_cursor.map(str::to_owned);
            return OwnerBriefInboxStep::Truncated;
        }
        self.pages_scanned += 1;
        let mut last_inspected: Option<InboxCursor> = None;
        let mut stopped = false;
        for message in messages {
            if self.pending.len() >= OWNER_BRIEF_PENDING_DECISION_LIMIT
                || self.pending_bytes >= OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT
                || self.scanned_records >= OWNER_BRIEF_INBOX_RECORD_LIMIT
            {
                self.truncated = true;
                self.next_cursor = last_inspected
                    .as_ref()
                    .map(InboxCursor::encode)
                    .or_else(|| requested_cursor.map(str::to_owned));
                stopped = true;
                break;
            }
            let cursor = InboxCursor {
                created_at_ms: message.created_at_ms,
                id: message.id.clone(),
            };
            if message.is_decision_pending() {
                let bytes = pending_decision_bytes(&message);
                if !self.pending.is_empty()
                    && self.pending_bytes.saturating_add(bytes)
                        > OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT
                {
                    self.truncated = true;
                    self.next_cursor = last_inspected
                        .as_ref()
                        .map(InboxCursor::encode)
                        .or_else(|| requested_cursor.map(str::to_owned));
                    stopped = true;
                    break;
                }
                self.pending_bytes = self.pending_bytes.saturating_add(bytes);
                self.pending.push(message);
            }
            last_inspected = Some(cursor);
            self.scanned_records = self.scanned_records.saturating_add(1);
        }
        if stopped {
            return OwnerBriefInboxStep::Truncated;
        }
        if self.pending.len() >= OWNER_BRIEF_PENDING_DECISION_LIMIT
            || self.pending_bytes >= OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT
            || self.scanned_records >= OWNER_BRIEF_INBOX_RECORD_LIMIT
        {
            if page_next_cursor.is_some() {
                self.truncated = true;
                self.next_cursor = last_inspected
                    .as_ref()
                    .map(InboxCursor::encode)
                    .or(page_next_cursor);
                return OwnerBriefInboxStep::Truncated;
            }
            return OwnerBriefInboxStep::Done;
        }
        if self.pages_scanned >= OWNER_BRIEF_INBOX_PAGE_LIMIT && page_next_cursor.is_some() {
            self.truncated = true;
            self.next_cursor = last_inspected
                .as_ref()
                .map(InboxCursor::encode)
                .or(page_next_cursor);
            return OwnerBriefInboxStep::Truncated;
        }
        let Some(next) = page_next_cursor else {
            return OwnerBriefInboxStep::Done;
        };
        if requested_cursor == Some(next.as_str()) {
            self.truncated = true;
            self.next_cursor = None;
            return OwnerBriefInboxStep::Truncated;
        }
        OwnerBriefInboxStep::Continue
    }

    /// Finish scanning and return the bounded pending-Inbox input.
    pub fn finish(self) -> OwnerBriefPendingInbox {
        OwnerBriefPendingInbox {
            messages: self.pending,
            truncated: self.truncated,
            next_cursor: self.next_cursor,
        }
    }
}

/// Bounded pending-Inbox input for building one Owner brief.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OwnerBriefPendingInbox {
    pub messages: Vec<InboxMessage>,
    pub truncated: bool,
    pub next_cursor: Option<String>,
}

fn pending_decision_bytes(message: &InboxMessage) -> usize {
    let choices: usize = message.decision.as_ref().map_or(0, |decision| {
        decision
            .choices
            .iter()
            .map(|choice| choice.id.len().saturating_add(choice.label.len()))
            .sum()
    });
    message
        .id
        .len()
        .saturating_add(message.markdown.len())
        .saturating_add(choices)
        .saturating_add(64)
}

/// Project one Owner brief from read-model values already loaded by the caller.
pub fn build_owner_brief(
    generated_at_ms: i64,
    snapshot: &GlobalSnapshot,
    spaces: &[Space],
    documents: &[Document],
    space_messages: &[SpaceMessage],
    pending_inbox: OwnerBriefPendingInbox,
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
        let status = task.status;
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

    let pending_inbox_decisions_truncated = pending_inbox.truncated;
    let pending_inbox_decisions_next_cursor = pending_inbox.next_cursor;
    let mut pending_inbox_decisions: Vec<OwnerBriefInboxDecision> = pending_inbox
        .messages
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
        pending_inbox_decisions_truncated,
        pending_inbox_decisions_next_cursor,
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

    fn summary(
        id: &str,
        space: &str,
        status: TaskStatus,
        updated_at_ms: i64,
    ) -> SnapshotTaskSummary {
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
            status,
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
            total_tasks: 8,
            workers: vec![
                worker("0000000000000002", false, Some(4), 0),
                worker("0000000000000001", true, Some(4), 1),
            ],
            tasks: vec![
                summary("0000000000000011", "ops", TaskStatus::Running, 50),
                summary("0000000000000012", "ops", TaskStatus::Queued, 40),
                summary("0000000000000013", "ops", TaskStatus::Held, 30),
                summary("0000000000000014", "ops", TaskStatus::Idle, 20),
                summary("0000000000000015", "ops", TaskStatus::Failed, 10),
                summary("0000000000000016", "ops", TaskStatus::Finished, 5),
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

        let brief = build_owner_brief(
            123,
            &snapshot,
            &spaces,
            &documents,
            &messages,
            OwnerBriefPendingInbox {
                messages: inbox,
                truncated: false,
                next_cursor: None,
            },
        );
        assert_eq!(brief.generated_at_ms, 123);
        assert!(brief.tasks_truncated);
        assert_eq!(brief.total_tasks, 8);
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
            OwnerBriefPendingInbox::default(),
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
            "pendingInboxDecisionsTruncated",
            "pendingInboxDecisionsNextCursor",
            "recentOwnerMentions",
        ] {
            assert!(value.get(key).is_some(), "missing {key}");
        }
        assert_eq!(
            value["spaces"][0]["documents"]["board"]["id"],
            "space:general:board"
        );
    }
    fn pending_decision(id: &str, created_at_ms: i64, markdown: &str) -> InboxMessage {
        let mut message = decision_message(id, "0000000000000011", created_at_ms, true);
        message.markdown = markdown.to_owned();
        message
    }

    #[test]
    fn inbox_scan_filters_pending_bounds_decisions_and_exposes_continuation() {
        let page_one: Vec<InboxMessage> = (0..10)
            .map(|index| {
                pending_decision(
                    &format!("msg_{:032x}", 1000 + index),
                    200 - index,
                    "decision",
                )
            })
            .chain(std::iter::once(decision_message(
                &format!("msg_{:032x}", 1099),
                "0000000000000011",
                190,
                false,
            )))
            .collect();
        let page_two: Vec<InboxMessage> = (10..20)
            .map(|index| {
                pending_decision(
                    &format!("msg_{:032x}", 1000 + index),
                    200 - index as i64,
                    "decision",
                )
            })
            .collect();

        let mut scan = OwnerBriefInboxScan::new();
        assert_eq!(
            scan.ingest_page(None, page_one, Some("cursor-after-page-one".into())),
            OwnerBriefInboxStep::Continue
        );
        assert_eq!(
            scan.ingest_page(
                Some("cursor-after-page-one"),
                page_two,
                Some("cursor-after-page-two".into())
            ),
            OwnerBriefInboxStep::Truncated
        );
        let finished = scan.finish();
        let pending = finished.messages;
        let truncated = finished.truncated;
        let next_cursor = finished.next_cursor;
        assert_eq!(pending.len(), OWNER_BRIEF_PENDING_DECISION_LIMIT);
        assert!(truncated);
        let cursor = InboxCursor::decode(next_cursor.as_deref().expect("continuation cursor"))
            .expect("valid cursor");
        assert_eq!(cursor.id, format!("msg_{:032x}", 1019));
        assert_eq!(cursor.created_at_ms, 181);

        let remaining: Vec<InboxMessage> = (20..25)
            .map(|index| {
                pending_decision(
                    &format!("msg_{:032x}", 1000 + index),
                    200 - index as i64,
                    "decision",
                )
            })
            .collect();
        let mut resumed = OwnerBriefInboxScan::new();
        assert_eq!(
            resumed.ingest_page(Some(&cursor.encode()), remaining, None),
            OwnerBriefInboxStep::Done
        );
        let finished = resumed.finish();
        let pending = finished.messages;
        let truncated = finished.truncated;
        let next_cursor = finished.next_cursor;
        assert_eq!(pending.len(), 5);
        assert!(!truncated);
        assert_eq!(next_cursor, None);
    }

    #[test]
    fn inbox_scan_page_budget_and_repeated_cursor_terminate() {
        let mut scan = OwnerBriefInboxScan::new();
        for page in 0..OWNER_BRIEF_INBOX_PAGE_LIMIT {
            let id = format!("msg_{:032x}", 3000 + page);
            let outcome = scan.ingest_page(
                Some(&format!("cursor-{page}")),
                vec![decision_message(
                    &id,
                    "0000000000000011",
                    page as i64,
                    false,
                )],
                Some(format!("cursor-{}", page + 1)),
            );
            if page + 1 == OWNER_BRIEF_INBOX_PAGE_LIMIT {
                assert_eq!(outcome, OwnerBriefInboxStep::Truncated);
            } else {
                assert_eq!(outcome, OwnerBriefInboxStep::Continue);
            }
        }
        let finished = scan.finish();
        let pending = finished.messages;
        let truncated = finished.truncated;
        let next_cursor = finished.next_cursor;
        assert!(pending.is_empty());
        assert!(truncated);
        assert!(next_cursor.is_some());

        let mut repeated = OwnerBriefInboxScan::new();
        assert_eq!(
            repeated.ingest_page(Some("cursor-x"), Vec::new(), Some("cursor-x".into())),
            OwnerBriefInboxStep::Truncated
        );
        let finished = repeated.finish();
        let truncated = finished.truncated;
        let next_cursor = finished.next_cursor;
        assert!(truncated);
        assert_eq!(next_cursor, None);
    }

    #[test]
    fn an_oversized_first_decision_advances_the_cursor_without_skipping_the_next() {
        let first = pending_decision(
            &format!("msg_{:032x}", 10),
            100,
            &"x".repeat(OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT),
        );
        let second = pending_decision(&format!("msg_{:032x}", 11), 99, "second");
        let mut scan = OwnerBriefInboxScan::new();
        assert_eq!(
            scan.ingest_page(None, vec![first.clone(), second.clone()], None),
            OwnerBriefInboxStep::Truncated
        );
        let result = scan.finish();
        assert_eq!(result.messages.as_slice(), std::slice::from_ref(&first));
        let cursor = result.next_cursor.unwrap();
        assert_eq!(InboxCursor::decode(&cursor).unwrap().id, first.id);
        let mut resumed = OwnerBriefInboxScan::new();
        assert_eq!(
            resumed.ingest_page(Some(&cursor), vec![second.clone()], None),
            OwnerBriefInboxStep::Done
        );
        assert_eq!(resumed.finish().messages, [second]);
    }

    #[test]
    fn inbox_scan_byte_budget_stops_before_the_next_pending_decision() {
        let first_id = format!("msg_{:032x}", 4000);
        let first = pending_decision(
            &first_id,
            100,
            &"a".repeat(OWNER_BRIEF_PENDING_DECISION_BYTE_LIMIT - 512),
        );
        let second = pending_decision(&format!("msg_{:032x}", 4001), 99, &"b".repeat(1_000));
        let mut scan = OwnerBriefInboxScan::new();
        assert_eq!(
            scan.ingest_page(None, vec![first, second], None),
            OwnerBriefInboxStep::Truncated
        );
        let finished = scan.finish();
        let pending = finished.messages;
        let truncated = finished.truncated;
        let next_cursor = finished.next_cursor;
        assert_eq!(pending.len(), 1);
        assert!(truncated);
        let cursor = InboxCursor::decode(next_cursor.as_deref().expect("continuation cursor"))
            .expect("valid cursor");
        assert_eq!(cursor.id, first_id);
    }
}
