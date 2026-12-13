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
    if !worker.permission_tier.is_global() {
        return Err(StoreError::OwnerTierRequired);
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

/// Proof of the credential actually presented by one authenticated coordination caller.
/// The digest is private and is never written to logs or returned on the wire.
#[derive(Clone)]
pub struct CoordinationCredential {
    worker_id: WorkerId,
    digest: String,
}

impl CoordinationCredential {
    pub fn new(worker_id: WorkerId, bearer: &str) -> Self {
        Self {
            worker_id,
            digest: protocol::sha256_hex(bearer.as_bytes()),
        }
    }
}

/// Recheck the original bearer and current authority inside the command transaction,
/// before even looking up an idempotent reply. Admin has no Worker credential.
pub(crate) fn authenticated_coordinator<'a>(
    conn: &Connection,
    credential: Option<&'a CoordinationCredential>,
) -> Result<Option<&'a WorkerId>, StoreError> {
    let Some(credential) = credential else {
        return Ok(None);
    };
    let stored: Option<String> = conn
        .query_row(
            "SELECT token_sha256 FROM workers WHERE worker_id = ?1 AND revoked = 0",
            [credential.worker_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if !stored
        .is_some_and(|digest| bool::from(digest.as_bytes().ct_eq(credential.digest.as_bytes())))
    {
        return Err(StoreError::Unauthorized);
    }
    require_coordinator(conn, Some(&credential.worker_id))?;
    Ok(Some(&credential.worker_id))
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
