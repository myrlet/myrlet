//! Task commands: submission, pending edits, cancellation, coordination-only finish, and
//! ownership takeover.
//!
//! Every coordination write first authenticates the writer's Task authority: the Admin
//! principal (`None`) or the effective owner of the Task or one of its ancestors. There is
//! no version fence; the single writer checks the unclaimed precondition in the transaction.
//!
//! The implementations live beside this module, grouped by responsibility: `editing`
//! (creation and pending edits), `lifecycle` (cancel, coordination finish, dependent
//! promotion), and `ownership` (takeover). This module is the one public surface.

use rusqlite::Transaction;

use myrlet_protocol::{HubEventEnvelope, TaskId, TaskStatus};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::tasks::{status_str, EVENT_TASK_QUEUED};

mod editing;
mod lifecycle;
mod ownership;

pub use editing::{create_task, update_task};
pub use lifecycle::{cancel_task, finish_coordination_task, promote_siblings};
pub use ownership::take_ownership;

/// Emit the `task.queued` event shared by creation, edits, and dependent promotion.
pub(super) fn queue_event(
    tx: &Transaction<'_>,
    task_id: &TaskId,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    insert_event(
        tx,
        EVENT_TASK_QUEUED,
        &serde_json::json!({
            "taskId": task_id.as_str(),
            "status": status_str(TaskStatus::Queued),
        }),
        now_ms,
    )
}
