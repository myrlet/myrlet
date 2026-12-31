//! Authority read for a live Task control request (`hub-api.md#live-task-control`).
//!
//! A control request writes nothing: no event, no Task column, no idempotency record. It
//! rechecks the presented credential's tier (Admin or an approved `owner`-tier Worker) or a
//! Space `collaborate` grant on the Task's Space, and reads the claim facts the Hub relays
//! on. Task Owner assignment is not an authorization boundary.

use rusqlite::Connection;

use protocol::{ExecutorKind, TaskId, TaskStatus, WorkerId};

use crate::access::Coordinator;
use crate::error::StoreError;
use crate::task_row::load_task;

/// The claim facts a live control request is relayed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlTarget {
    pub status: TaskStatus,
    pub claimed_worker_id: Option<WorkerId>,
    pub executor_kind: Option<ExecutorKind>,
}

/// Recheck the caller's live-control authority and read the claim facts.
///
/// Admin and any approved `owner`-tier Worker hold Task management authority. An approved
/// Worker also qualifies when it holds `collaborate` on the Task's Space. A Task outside
/// the Worker's read visibility is concealed as `NotFound`, matching read APIs; a visible Task
/// without collaborate is refused with `NotTaskOwner`.
pub fn control_target(
    conn: &Connection,
    task_id: &TaskId,
    credential: &Coordinator,
) -> Result<ControlTarget, StoreError> {
    let verified = credential.verified_worker(conn)?;
    let row = load_task(conn, task_id)?;
    if let Some((worker_id, tier, approval)) = verified {
        let approved = approval == protocol::WorkerApprovalStatus::Approved;
        if !approved || !tier.is_global() {
            if !crate::scoped::can_read_task(conn, worker_id, task_id)? {
                return Err(StoreError::NotFound);
            }
            if !approved
                || !crate::grants::has_access(
                    conn,
                    worker_id,
                    &row.space_id,
                    protocol::SpaceAccessLevel::Collaborate,
                )?
            {
                return Err(StoreError::NotTaskOwner);
            }
        }
    }
    Ok(ControlTarget {
        status: row.status,
        claimed_worker_id: row
            .claim
            .as_ref()
            .filter(|claim| claim.is_active())
            .map(|claim| claim.worker_id.clone()),
        executor_kind: row.executor_kind(),
    })
}
