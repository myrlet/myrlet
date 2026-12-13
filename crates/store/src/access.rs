//! Recheck Worker revocation, coordination tier, and Task claimant inside Store writes.

use rusqlite::{Connection, OptionalExtension};
use subtle::ConstantTimeEq;

use protocol::WorkerId;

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

/// The Hub admits Admin credentials at the HTTP boundary. A Worker credential
/// must also survive rotation, revocation and tier changes while waiting to write.
#[derive(Clone)]
pub enum Coordinator {
    Admin,
    Worker(WorkerProof),
}

#[derive(Clone)]
pub struct WorkerProof {
    worker_id: WorkerId,
    digest: String,
}

impl Coordinator {
    pub fn worker(worker_id: WorkerId, bearer: &str) -> Self {
        Self::Worker(WorkerProof {
            worker_id,
            digest: protocol::sha256_hex(bearer.as_bytes()),
        })
    }
    pub(crate) fn owner(&self) -> Option<&WorkerId> {
        match self {
            Self::Admin => None,
            Self::Worker(proof) => Some(&proof.worker_id),
        }
    }
    pub(crate) fn authenticate(&self, conn: &Connection) -> Result<(), StoreError> {
        let Self::Worker(proof) = self else {
            return Ok(());
        };
        let (digest, tier): (String, String) = conn
            .query_row(
                "SELECT token_sha256,permission_tier FROM workers WHERE worker_id=?1 AND revoked=0",
                [proof.worker_id.as_str()],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(StoreError::Unauthorized)?;
        if !bool::from(digest.as_bytes().ct_eq(proof.digest.as_bytes())) {
            return Err(StoreError::Unauthorized);
        }
        if !crate::workers::parse_permission_tier(&tier)?.is_global() {
            return Err(StoreError::OwnerTierRequired);
        }
        Ok(())
    }
}

/// The two visibility levels of a global Worker detail read.
#[derive(Clone, Copy)]
pub enum WorkerView {
    Admin,
    Owner,
}

/// Cheap claimant check for streaming ingress, repeated at publication.
pub(crate) fn require_upload(
    conn: &Connection,
    worker: &WorkerId,
    id: &protocol::TaskId,
) -> Result<(), StoreError> {
    require_active_worker(conn, worker)?;
    if !crate::scoped::worker_claimed(conn, worker, id)? {
        return Err(StoreError::Unauthorized);
    }
    Ok(())
}
