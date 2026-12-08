//! Task commands: submission, pending edits, draft creation and manual trigger,
//! cancellation, coordination-only finish, and ownership takeover.
//!
//! Every coordination write first authenticates the writer's Task authority: the Admin
//! principal (`None`) or the effective owner of the Task or one of its ancestors. There is
//! no version fence; the single writer checks the unclaimed precondition in the transaction.
//!
//! The implementations live beside this module, grouped by responsibility: `editing`
//! (creation and pending edits), `drafts` (draft creation and the explicit manual trigger),
//! `control` (the write-authority read of a live control request), `lifecycle` (cancel,
//! coordination finish, dependent promotion), and `ownership` (takeover). This module is the
//! one public surface.

use rusqlite::Transaction;

use myrlet_protocol::{HubEventEnvelope, TaskId, TaskStatus};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::task_row::TaskRow;
use crate::tasks::{EVENT_TASK_CREATED, EVENT_TASK_QUEUED};

mod control;
mod drafts;
mod editing;
mod lifecycle;
mod ownership;

pub use control::{control_target, ControlTarget};
pub use drafts::{create_draft, trigger_task};
pub use editing::{create_task, update_task};
pub use lifecycle::{cancel_task, finish_coordination_task, promote_siblings};
pub use ownership::take_ownership;

/// Emit the `task.created` event shared by Task submission and Bundle import.
pub(crate) fn created_event(
    tx: &Transaction<'_>,
    row: &TaskRow,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    insert_event(
        tx,
        EVENT_TASK_CREATED,
        &serde_json::json!({
            "taskId": row.id.as_str(),
            "parentTaskId": row.parent_task_id.as_ref().map(TaskId::as_str),
            "rootTaskId": row.root_task_id.as_str(),
            "ownerWorkerId": row.owner_worker_id.as_ref().map(myrlet_protocol::WorkerId::as_str),
            "status": row.status.as_str(),
        }),
        now_ms,
    )
}

/// Emit the `task.queued` event shared by creation, edits, and dependent promotion.
pub(crate) fn queue_event(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    insert_event(
        tx,
        EVENT_TASK_QUEUED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": TaskStatus::Queued.as_str(),
        }),
        now_ms,
    )
}
