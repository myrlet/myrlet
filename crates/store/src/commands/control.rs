//! Authority read for a live Task control request (`hub-api.md#live-task-control`).
//!
//! A control request writes nothing: no event, no Task column, no idempotency record. It
//! still needs the same Task write authority as cancel, rechecked against the presented
//! credential, plus the claim facts the Hub relays on.

use rusqlite::Connection;

use protocol::{ExecutorKind, TaskId, TaskStatus, WorkerId};

use crate::access::Coordinator;
use crate::error::StoreError;
use crate::task_row::load_task;
use crate::tasks::require_authority;

/// The claim facts a live control request is relayed on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlTarget {
    pub status: TaskStatus,
    pub claimed_worker_id: Option<WorkerId>,
    pub executor_kind: Option<ExecutorKind>,
}

/// Recheck the caller's Task write authority (as for cancel) and read the claim facts.
pub fn control_target(
    conn: &Connection,
    task_id: &TaskId,
    credential: &Coordinator,
) -> Result<ControlTarget, StoreError> {
    credential.authenticate(conn)?;

    require_authority(conn, task_id, credential)?;
    let row = load_task(conn, task_id)?;
    Ok(ControlTarget {
        status: row.status.ok_or(StoreError::InvalidTransition)?,
        claimed_worker_id: row
            .claim
            .as_ref()
            .filter(|claim| claim.is_active())
            .map(|claim| claim.worker_id.clone()),
        executor_kind: row.executor_kind(),
    })
}
