//! Recheck Worker revocation, coordination tier, and Task claimant inside Store writes.

use rusqlite::Connection;

use myrlet_protocol::{PermissionTier, WorkerId};

use crate::error::StoreError;
use crate::task_row::TaskRow;
use crate::workers::{load_worker, WorkerRow};

/// Load a Worker that is still trusted, or report its credential as no longer valid.
pub fn require_active_worker(
    conn: &Connection,
    worker_id: &WorkerId,
) -> Result<WorkerRow, StoreError> {
    let worker = match load_worker(conn, worker_id) {
        Ok(worker) => worker,
        // An identity with no stored row cannot have authenticated; treat it as rejected
        // rather than leaking "record not found" from an authorization check.
        Err(StoreError::NotFound) => return Err(StoreError::Unauthorized),
        Err(error) => return Err(error),
    };
    if worker.revoked {
        return Err(StoreError::Unauthorized);
    }
    Ok(worker)
}

/// Require a coordination caller's authority as it stands in this transaction.
///
/// `None` is the Admin principal. A Worker principal must still be unrevoked and
/// `owner`-tier: a revoked credential is `Unauthorized`, while a demoted one loses
/// coordination authority even though it keeps the stored `ownerWorkerId`.
pub fn require_coordinator(
    conn: &Connection,
    worker_id: Option<&WorkerId>,
) -> Result<(), StoreError> {
    let Some(worker_id) = worker_id else {
        return Ok(());
    };
    let worker = require_active_worker(conn, worker_id)?;
    if worker.permission_tier != PermissionTier::Owner {
        return Err(StoreError::NotTaskOwner);
    }
    Ok(())
}

/// Require the authenticated Worker to be unrevoked and the Task's claimant.
pub fn require_claimant(
    conn: &Connection,
    task: &TaskRow,
    worker_id: &WorkerId,
) -> Result<(), StoreError> {
    require_active_worker(conn, worker_id)?;
    if task.claimed_worker_id.as_ref() != Some(worker_id) {
        return Err(StoreError::Unauthorized);
    }
    Ok(())
}
