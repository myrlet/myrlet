//! Authority read for a live Task control request (`hub-api.md#live-task-control`).
//!
//! A control request writes nothing: no event, no Task column, no idempotency record. It
//! still needs the same Task write authority as cancel, rechecked against the presented
//! credential, plus the claim facts the Hub relays on.

use rusqlite::Connection;

use myrlet_protocol::{ExecutorKind, TaskId, TaskRecord, TaskStatus, WorkerId};

use crate::access::{authenticated_coordinator, CoordinationCredential};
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

impl From<&TaskRecord> for ControlTarget {
    fn from(record: &TaskRecord) -> Self {
        Self {
            status: record.status,
            claimed_worker_id: record.claimed_worker_id.clone(),
            executor_kind: record.executor_kind,
        }
    }
}

/// Recheck the caller's Task write authority (as for cancel) and read the claim facts.
pub fn control_target(
    conn: &Connection,
    task_id: &TaskId,
    credential: Option<&CoordinationCredential>,
) -> Result<ControlTarget, StoreError> {
    let caller = authenticated_coordinator(conn, credential)?;
    require_authority(conn, task_id, caller)?;
    let row = load_task(conn, task_id)?;
    Ok(ControlTarget {
        status: row.status,
        claimed_worker_id: row.claimed_worker_id,
        executor_kind: row.executor_kind,
    })
}
