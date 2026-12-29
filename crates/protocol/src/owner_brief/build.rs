//! Pure projection from existing read models into one Owner brief.

use std::collections::HashMap;

use crate::attention::mentions_owner_or_admin;
use crate::chat::SpaceMessage;
use crate::document::{Document, DocumentMetadata, DocumentSlot};
use crate::id::{SpaceId, TaskId};
use crate::snapshot::{GlobalSnapshot, SnapshotTaskSummary};
use crate::space::Space;
use crate::task::TaskStatus;

use super::{
    OwnerBrief, OwnerBriefDocumentPointer, OwnerBriefDocuments, OwnerBriefInboxDecision,
    OwnerBriefMentionInput, OwnerBriefOwnerMention, OwnerBriefPendingInbox, OwnerBriefSpace,
    OwnerBriefSpaceTasks, OwnerBriefTask, OwnerBriefWorker, OwnerBriefWorkers,
    OWNER_BRIEF_RECENT_MENTION_LIMIT,
};

/// Project one Owner brief from read-model values already loaded by the caller.
pub fn build_owner_brief(
    generated_at_ms: i64,
    snapshot: &GlobalSnapshot,
    spaces: &[Space],
    documents: &[Document],
    space_messages: &[SpaceMessage],
    pending_inbox: OwnerBriefPendingInbox,
) -> OwnerBrief {
    let document_metadata: Vec<DocumentMetadata> =
        documents.iter().map(DocumentMetadata::from).collect();
    let owner_mentions = OwnerBriefMentionInput {
        mentions: space_messages
            .iter()
            .filter(|message| mentions_owner_or_admin(message))
            .map(OwnerBriefOwnerMention::from)
            .collect(),
        truncated: false,
        next_cursor: None,
    };
    build_owner_brief_projected(
        generated_at_ms,
        snapshot,
        spaces,
        &document_metadata,
        owner_mentions,
        pending_inbox,
    )
}

/// Project one Owner brief from metadata-only Document pointers and pre-filtered mentions.
pub fn build_owner_brief_projected(
    generated_at_ms: i64,
    snapshot: &GlobalSnapshot,
    spaces: &[Space],
    documents: &[DocumentMetadata],
    owner_mentions: OwnerBriefMentionInput,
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

    let documents: HashMap<&str, &DocumentMetadata> = documents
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

    let recent_owner_mentions_truncated = owner_mentions.truncated;
    let recent_owner_mentions_next_cursor = owner_mentions.next_cursor;
    let mut recent_owner_mentions = owner_mentions.mentions;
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
        recent_owner_mentions_truncated,
        recent_owner_mentions_next_cursor,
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

fn document_pointer(
    id: &str,
    documents: &HashMap<&str, &DocumentMetadata>,
) -> OwnerBriefDocumentPointer {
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
