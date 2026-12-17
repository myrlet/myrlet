//! Task commands: submission, pending edits, draft creation and manual trigger,
//! cancellation, and ownership takeover.
//!
//! Every coordination write first authenticates the writer's tier: the Admin principal or an
//! unrevoked `owner`-tier Worker. Task Owner assignment and Task Tree ancestry are
//! coordination metadata, not authorization boundaries. There is no version fence; the
//! single writer checks the unclaimed precondition in the transaction.
//!
//! The implementations live beside this module, grouped by responsibility: `editing`
//! (creation and pending edits), `drafts` (draft creation and the manual trigger), `control`
//! (the authority read of a live control request), `lifecycle` (cancel, dependent promotion),
//! and `ownership` (takeover). This module is the one public surface.

use std::collections::HashSet;

use rusqlite::Transaction;

use protocol::{HubEventEnvelope, TaskDefinition, TaskId, TaskStatus};

use crate::capability::validate_required_capabilities as validate_capabilities;
use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::{load_task, TaskRow};
use crate::tasks::{
    allocate_task_id, insert_task_with_status, place_new_task, validate_source_task, NewTask,
    EVENT_TASK_CREATED, EVENT_TASK_QUEUED, EVENT_TASK_UPDATED,
};

mod control;
mod drafts;
mod editing;
mod lifecycle;
mod ownership;

pub use control::{control_target, ControlTarget};
pub use drafts::{create_draft, trigger_task};
pub use editing::{create_task, update_task};
pub use lifecycle::{cancel_task, promote_siblings};
pub use ownership::take_ownership;

/// Emit the `task.created` event shared by Task submission and Bundle import.
pub(crate) fn created_event(row: &TaskRow, now_ms: i64) -> HubEventEnvelope {
    invalidation(
        EVENT_TASK_CREATED,
        serde_json::json!({
            "taskId": row.id.as_str(),
            "parentTaskId": row.parent_task_id.as_ref().map(TaskId::as_str),
            "rootTaskId": row.root_task_id.as_str(),
            "ownerWorkerId": row.owner_worker_id.as_ref().map(protocol::WorkerId::as_str),
            "status": row.status,
        }),
        now_ms,
    )
}

/// Emit the `task.queued` event shared by creation, edits, and dependent promotion.
pub(crate) fn queue_event(task_id: &TaskId, now_ms: i64) -> HubEventEnvelope {
    invalidation(
        EVENT_TASK_QUEUED,
        serde_json::json!({
            "taskId": task_id.as_str(),
            "status": TaskStatus::Queued.as_str(),
        }),
        now_ms,
    )
}

/// Validate a new Task, place it in the tree, insert it with `status`, and load its row.
///
/// Submission, draft creation, and Schedule occurrence creation share these rules and differ
/// only in the status they store. `owner_worker_id` is coordination metadata and the
/// immutable audit provenance `createdByWorkerId`.
pub(crate) fn insert_new_task(
    tx: &Transaction<'_>,
    def: &TaskDefinition,
    credential: &crate::access::Coordinator,
    status: TaskStatus,
    now_ms: i64,
) -> Result<TaskRow, StoreError> {
    let id = allocate_task_id(tx, &mut HashSet::new())?;
    validate_source_task(tx, def)?;
    validate_capabilities(tx, def)?;
    crate::space::require_space(tx, def)?;
    let (root_task_id, depth) = place_new_task(tx, def, &id)?;
    insert_task_with_status(
        tx,
        &NewTask {
            id: &id,
            root_task_id: &root_task_id,
            depth,
            owner_worker_id: credential.owner(),
            created_by_worker_id: credential.owner(),
        },
        def,
        status,
        now_ms,
    )?;
    load_task(tx, &id)
}

/// Emit the `task.updated` event and, when the Task became `queued`, its `task.queued` event.
fn task_status_events(
    task_id: &TaskId,
    status: Option<TaskStatus>,
    now_ms: i64,
) -> Vec<HubEventEnvelope> {
    let mut events = vec![invalidation(
        EVENT_TASK_UPDATED,
        serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status,
        }),
        now_ms,
    )];
    if status == Some(TaskStatus::Queued) {
        events.push(queue_event(task_id, now_ms));
    }
    events
}
