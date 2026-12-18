//! Recheck Worker revocation, coordination tier, and Task claimant inside Store writes.

use rusqlite::{Connection, OptionalExtension};
use subtle::ConstantTimeEq;

use protocol::{PermissionTier, TaskId, WorkerId};

use crate::error::StoreError;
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
///
/// The claim check does not load the Task, so a missing Task and a Task claimed by another
/// Worker both fail as `Unauthorized` instead of revealing whether the Task exists.
pub fn require_claimant(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<(), StoreError> {
    require_active_worker(conn, worker_id)?;
    if !crate::scoped::worker_claimed(conn, worker_id, task_id)? {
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

    /// The Worker identity of a Worker principal, or `None` for Admin.
    pub(crate) fn owner(&self) -> Option<&WorkerId> {
        match self {
            Self::Admin => None,
            Self::Worker(proof) => Some(&proof.worker_id),
        }
    }

    /// Stable caller identity used to serialize an operation by its idempotency key.
    pub fn idempotency_caller(&self) -> &str {
        match self {
            Self::Admin => "admin",
            Self::Worker(proof) => proof.worker_id.as_str(),
        }
    }

    /// Require Admin or an unrevoked `owner`-tier Worker. Task Owner assignment is not an
    /// authorization boundary; coordination authority comes from this tier alone.
    pub(crate) fn authenticate(&self, conn: &Connection) -> Result<(), StoreError> {
        if self
            .verified_worker(conn)?
            .is_some_and(|(_, tier)| !tier.is_global())
        {
            return Err(StoreError::OwnerTierRequired);
        }
        Ok(())
    }

    /// Recheck the presented credential under the writer before applying the operation's
    /// tier rules. Only an authenticated Admin has no Worker identity.
    pub(crate) fn verified_worker(
        &self,
        conn: &Connection,
    ) -> Result<Option<(&WorkerId, PermissionTier)>, StoreError> {
        let Self::Worker(proof) = self else {
            return Ok(None);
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
        Ok(Some((
            &proof.worker_id,
            crate::workers::parse_permission_tier(&tier)?,
        )))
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
    id: &TaskId,
) -> Result<(), StoreError> {
    require_claimant(conn, worker, id)
}
