//! Worker enrollment: one-time pairing codes, credential redemption, and constant-time
//! bearer verification.

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use subtle::ConstantTimeEq;

use protocol::{
    sha256_hex, CreateEnrollmentCodeResponse, HubEventEnvelope, PairWorkerRequest, PermissionTier,
    WorkerApprovalStatus, WorkerCredentials, WorkerId,
};

use crate::error::{stored_id, StoreError};
use crate::events::invalidation;
use crate::settings::load_settings;
use crate::workers::{
    approval_str, parse_approval, parse_permission_tier, random_hex, CREDENTIAL_BYTES,
    DEFAULT_TTL_SECS, ENROLLMENT_CODE_BYTES, EVENT_WORKER_PAIRED, MAX_TTL_SECS,
};

/// Bound on how many random Worker IDs are tried before failing closed.
const MAX_WORKER_ID_ATTEMPTS: u8 = 8;

/// Primary-key lookup for a live pairing code; consumed rows are filtered in the same seek.
const REDEEM_PAIRING_CODE_SQL: &str = "SELECT code_sha256, suggested_worker_id, expires_at_ms, \
     auto_approve FROM enrollment_codes WHERE code_sha256 = ?1 AND consumed_at_ms IS NULL";

/// Retention sweep for expired or consumed pairing codes; both sides of the disjunction seek
/// their own index instead of scanning the table.
const PRUNE_ENROLLMENT_CODES_SQL: &str = "DELETE FROM enrollment_codes \
     WHERE (expires_at_ms < ?1) \
        OR (consumed_at_ms IS NOT NULL AND consumed_at_ms < ?1)";

/// Indexed verifier lookup for Worker bearer authentication. The unique index proves at most
/// one row; the caller still confirms it in constant time and checks revocation.
const AUTHENTICATE_WORKER_SQL: &str = "SELECT worker_id, token_sha256, revoked, permission_tier, \
     approval FROM workers WHERE token_sha256 = ?1";

/// Generate a Worker ID that no stored Worker already uses, including revoked Workers.
///
/// An explicitly supplied identity may still re-pair a revoked Worker, but an automatic
/// one must never resurrect an existing (or revoked) identity.
fn generate_unused_worker_id(tx: &Transaction<'_>) -> Result<WorkerId, StoreError> {
    allocate_worker_id_with(WorkerId::generate, |id| worker_exists(tx, id))
}

/// The allocation loop, with the candidate source and existence check injected for tests.
fn allocate_worker_id_with(
    mut candidate: impl FnMut() -> WorkerId,
    mut exists: impl FnMut(&WorkerId) -> Result<bool, StoreError>,
) -> Result<WorkerId, StoreError> {
    for _ in 0..MAX_WORKER_ID_ATTEMPTS {
        let id = candidate();
        if !exists(&id)? {
            return Ok(id);
        }
    }
    Err(StoreError::internal(
        "could not allocate an unused Worker ID",
    ))
}

fn worker_exists(tx: &Transaction<'_>, id: &WorkerId) -> Result<bool, StoreError> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM workers WHERE worker_id = ?1",
            params![id.as_str()],
            |_| Ok(()),
        )
        .optional()?
        .is_some())
}

/// Issue a short-lived one-time pairing code; only its SHA-256 verifier is stored.
pub fn create_enrollment_code(
    conn: &Connection,
    ttl_secs: Option<u64>,
    suggested_worker_id: Option<&WorkerId>,
    auto_approve: bool,
    now_ms: i64,
) -> Result<CreateEnrollmentCodeResponse, StoreError> {
    let ttl = ttl_secs.unwrap_or(DEFAULT_TTL_SECS).clamp(1, MAX_TTL_SECS);
    let code = random_hex(ENROLLMENT_CODE_BYTES);
    let expires_at_ms = now_ms + (ttl as i64) * 1_000;
    conn.execute(
        "INSERT INTO enrollment_codes \
         (code_sha256, suggested_worker_id, auto_approve, expires_at_ms, consumed_at_ms, \
          created_at_ms) \
         VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
        params![
            sha256_hex(code.as_bytes()),
            suggested_worker_id.map(WorkerId::as_str),
            i64::from(auto_approve),
            expires_at_ms,
            now_ms
        ],
    )?;
    Ok(CreateEnrollmentCodeResponse {
        enrollment_code: code,
        expires_at_ms,
        suggested_worker_id: suggested_worker_id.cloned(),
        auto_approve,
    })
}

/// Delete expired or already-consumed pairing codes older than `retention_ms`.
///
/// A one-time code is useless once redeemed or expired, so it never needs to outlive that
/// moment; the small retention keeps a recently redeemed code inspectable for debugging.
/// Returns how many rows were removed.
pub fn prune_enrollment_codes(
    conn: &Connection,
    now_ms: i64,
    retention_ms: i64,
) -> Result<usize, StoreError> {
    let cutoff = now_ms.saturating_sub(retention_ms);
    let removed = conn.execute(PRUNE_ENROLLMENT_CODES_SQL, params![cutoff])?;
    Ok(removed)
}

/// `EXPLAIN QUERY PLAN` for the pairing-code retention prune.
///
/// Test-only performance guard: the expiry and partial consumption indexes must serve both
/// sides of the disjunction so the sweep never scans every pairing code.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_prune_enrollment_codes(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(
        conn,
        &format!("EXPLAIN QUERY PLAN {PRUNE_ENROLLMENT_CODES_SQL}"),
    )
}

/// Redeem a pairing code in one step: bind a Worker and hand back its only plaintext credential.
/// A fresh pairing (or a re-pair after revocation) starts a new approval decision, resets
/// the permission tier to `worker`, clears the stored attributes and the latest inventory.
/// The code's `suggestedWorkerId` only supplies a default when the request omits `workerId`;
/// an explicit request identity wins, so a suggestion never binds the pairing.
/// One pairing commit: credentials, invalidation, and the post-commit pending-approval
/// notification occurrence when the new Worker requires Admin approval.
pub struct PairingOutcome {
    pub credentials: WorkerCredentials,
    pub event: HubEventEnvelope,
    pub notification: Option<protocol::EventOccurrence>,
}

pub fn redeem_pairing_code(
    conn: &mut Connection,
    request: &PairWorkerRequest,
    now_ms: i64,
) -> Result<PairingOutcome, StoreError> {
    let code_sha256 = sha256_hex(request.enrollment_code.as_bytes());
    let tx = conn.transaction()?;
    let matched = tx
        .query_row(
            REDEEM_PAIRING_CODE_SQL,
            params![code_sha256.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, i64>(3)?,
                ))
            },
        )
        .optional()?;
    let Some((matched_hash, suggested, expires_at_ms, auto_approve)) = matched else {
        return Err(StoreError::Unauthorized);
    };
    let equal: bool = matched_hash.as_bytes().ct_eq(code_sha256.as_bytes()).into();
    if !equal {
        return Err(StoreError::Unauthorized);
    }
    if expires_at_ms <= now_ms {
        return Err(StoreError::Unauthorized);
    }
    let suggested = suggested
        .map(|raw| stored_id::<WorkerId>("suggested_worker_id", raw))
        .transpose()?;
    let worker_id = match &request.worker_id {
        Some(worker_id) => worker_id.clone(),
        None => match suggested {
            Some(worker_id) => worker_id,
            None => generate_unused_worker_id(&tx)?,
        },
    };
    let enrolled = tx
        .query_row(
            "SELECT revoked FROM workers WHERE worker_id = ?1",
            params![worker_id.as_str()],
            |row| row.get::<_, i64>(0),
        )
        .optional()?;
    if enrolled == Some(0) {
        return Err(StoreError::invalid("worker is already enrolled"));
    }
    let approval = if !load_settings(&tx)?.require_worker_approval || auto_approve != 0 {
        WorkerApprovalStatus::Approved
    } else {
        WorkerApprovalStatus::Pending
    };
    let credential = random_hex(CREDENTIAL_BYTES);
    tx.execute(
        "INSERT INTO workers \
         (worker_id, token_sha256, revoked, approval, permission_tier, draining, name, \
          inventory_json, last_seen_at_ms, created_at_ms, rotated_at_ms) \
         VALUES (?1, ?2, 0, ?3, 'worker', 0, NULL, NULL, NULL, ?4, NULL) \
         ON CONFLICT(worker_id) DO UPDATE SET \
         token_sha256 = excluded.token_sha256, revoked = 0, approval = excluded.approval, \
         permission_tier = 'worker', draining = 0, name = NULL, inventory_json = NULL, \
         rotated_at_ms = ?4",
        params![
            worker_id.as_str(),
            sha256_hex(credential.as_bytes()),
            approval_str(approval),
            now_ms
        ],
    )?;
    tx.execute(
        "UPDATE enrollment_codes SET consumed_at_ms = ?1 WHERE code_sha256 = ?2",
        params![now_ms, matched_hash],
    )?;
    // Re-pairing a revoked Worker is a fresh trust decision: explicit Space grants from
    // the earlier enrollment do not follow the new credential.
    tx.execute(
        "DELETE FROM space_worker_grants WHERE worker_id = ?1",
        params![worker_id.as_str()],
    )?;
    let notification = (approval == WorkerApprovalStatus::Pending).then(|| {
        protocol::EventOccurrence::worker_pending_approval(worker_id.clone(), &matched_hash, now_ms)
    });
    let event = invalidation(
        EVENT_WORKER_PAIRED,
        serde_json::json!({
            "workerId": worker_id.as_str(),
            "approval": approval_str(approval),
        }),
        now_ms,
    );
    tx.commit()?;
    Ok(PairingOutcome {
        credentials: WorkerCredentials {
            worker_id,
            credential,
        },
        event,
        notification,
    })
}

/// `EXPLAIN QUERY PLAN` for pairing-code redemption.
///
/// Test-only performance guard: the primary key must serve the hash lookup instead of
/// scanning every unconsumed code.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_redeem_pairing_code(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(
        conn,
        &format!("EXPLAIN QUERY PLAN {REDEEM_PAIRING_CODE_SQL}"),
    )
}

/// One authenticated Worker principal: its identity and server-controlled trust state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedWorker {
    pub worker_id: WorkerId,
    pub permission_tier: PermissionTier,
    pub approval: WorkerApprovalStatus,
}

/// Indexed bearer verification of the stored SHA-256 verifier, confirmed in constant time.
///
/// The tier and approval are read from the same row as the verifier, so a client can never
/// present trust state different from what the Hub stores.
pub fn authenticate_worker(
    conn: &Connection,
    bearer_token: &str,
) -> Result<AuthenticatedWorker, StoreError> {
    if bearer_token.is_empty() {
        return Err(StoreError::Unauthorized);
    }
    let presented = sha256_hex(bearer_token.as_bytes());
    let matched = conn
        .query_row(
            AUTHENTICATE_WORKER_SQL,
            params![presented.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, i64>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                ))
            },
        )
        .optional()?;
    let Some((worker_id, stored, revoked, tier, approval)) = matched else {
        return Err(StoreError::Unauthorized);
    };
    let matches: bool = stored.as_bytes().ct_eq(presented.as_bytes()).into();
    if !matches || revoked != 0 {
        return Err(StoreError::Unauthorized);
    }
    Ok(AuthenticatedWorker {
        worker_id: stored_id("workers.worker_id", worker_id)?,
        permission_tier: parse_permission_tier(&tier)?,
        approval: parse_approval(&approval)?,
    })
}

/// `EXPLAIN QUERY PLAN` for Worker bearer authentication.
///
/// Test-only performance guard: the unique verifier index must serve every authenticated
/// Worker request instead of scanning the workers table.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_authenticate_worker(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(
        conn,
        &format!("EXPLAIN QUERY PLAN {AUTHENTICATE_WORKER_SQL}"),
    )
}

/// The Worker a presented token still authenticates, with its current tier.
///
/// A long-lived stream (SSE) uses this to revalidate its *original* credential: rotation
/// and revocation fail immediately, and the returned tier exposes a demotion. It never
/// accepts the Admin principal.
pub fn reauthenticate(
    conn: &Connection,
    bearer_token: &str,
) -> Result<Option<AuthenticatedWorker>, StoreError> {
    match authenticate_worker(conn, bearer_token) {
        Ok(worker) => Ok(Some(worker)),
        Err(StoreError::Unauthorized) => Ok(None),
        Err(error) => Err(error),
    }
}

/// Pair a Worker whose credential is exactly `token` and approve it.
///
/// This exists only for tests that must prove the Admin token and a Worker credential are
/// separate principals even when their raw values collide; production pairing always
/// generates a random credential.
#[cfg(any(test, feature = "test-support"))]
pub fn pair_with_credential(
    conn: &mut Connection,
    worker_id: &WorkerId,
    token: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO workers \
         (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
         VALUES (?1, ?2, 0, 'approved', 'worker', ?3) \
         ON CONFLICT(worker_id) DO UPDATE SET token_sha256 = excluded.token_sha256, \
         revoked = 0, approval = 'approved', permission_tier = 'worker', draining = 0",
        params![worker_id.as_str(), sha256_hex(token.as_bytes()), now_ms],
    )?;
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn automatic_worker_ids_skip_every_existing_identity() {
        let revoked = WorkerId::generate();
        let free = WorkerId::generate();
        let mut candidates = [revoked.clone(), revoked.clone(), free.clone()].into_iter();
        let id = allocate_worker_id_with(
            || candidates.next().expect("candidate"),
            |candidate| Ok(*candidate == revoked),
        )
        .expect("a free candidate is available");
        assert_eq!(id, free);
    }

    #[test]
    fn automatic_worker_allocation_fails_closed_when_no_candidate_is_free() {
        let blocked = WorkerId::generate();
        let error = allocate_worker_id_with(|| blocked.clone(), |_| Ok(true))
            .expect_err("every candidate already exists");
        assert!(matches!(error, StoreError::Internal(_)));
    }

    #[test]
    fn production_worker_lookup_counts_a_revoked_row_as_occupied() {
        let mut conn = Connection::open_in_memory().expect("in-memory database");
        crate::schema::initialize(&conn, false).expect("schema");
        let revoked = WorkerId::generate();
        let absent = WorkerId::generate();
        conn.execute(
            "INSERT INTO workers (worker_id, token_sha256, revoked, approval, \
             permission_tier, created_at_ms) \
             VALUES (?1, 'x', 1, 'approved', 'worker', 0)",
            params![revoked.as_str()],
        )
        .expect("insert revoked worker");
        let tx = conn.transaction().expect("transaction");
        assert!(worker_exists(&tx, &revoked).expect("lookup"));
        assert!(!worker_exists(&tx, &absent).expect("lookup"));
    }
}
