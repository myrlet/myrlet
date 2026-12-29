//! Worker rows: the stored trust decision, Admin-set attributes, and latest inventory.
//!
//! The row carries no connection epoch, scheduling revision, or configuration snapshot:
//! connectivity is Hub memory, and the inventory is only the latest `worker.hello` report.

use rand::RngCore;
use rusqlite::{params, Connection, OptionalExtension};

use protocol::{PermissionTier, WorkerApprovalStatus, WorkerId, WorkerInventory};

use crate::error::{stored_id, StoreError};
use crate::idempotency::hex;

pub(crate) const CREDENTIAL_BYTES: usize = 32;
pub(crate) const ENROLLMENT_CODE_BYTES: usize = 16;
pub(crate) const DEFAULT_TTL_SECS: u64 = 900;
pub(crate) const MAX_TTL_SECS: u64 = 86_400;

pub const EVENT_WORKER_PAIRED: &str = "worker.paired";
pub const EVENT_WORKER_ROTATED: &str = "worker.rotated";
pub const EVENT_WORKER_REVOKED: &str = "worker.revoked";
pub const EVENT_WORKER_APPROVED: &str = "worker.approved";
pub const EVENT_WORKER_UPDATED: &str = "worker.updated";
pub const EVENT_WORKER_INVENTORY_REPORTED: &str = "worker.inventory_reported";
/// Live connectivity hint. It is published by the Hub's connection state, not the store,
/// because presence is Hub memory rather than a stored fact.
pub const EVENT_WORKER_PRESENCE: &str = "worker.presence";

/// Stored Worker row before the derived Snapshot fields.
#[derive(Debug, Clone)]
pub struct WorkerRow {
    pub worker_id: WorkerId,
    pub revoked: bool,
    pub approval: WorkerApprovalStatus,
    /// Server-controlled tier of this Worker principal; never supplied by a client.
    pub permission_tier: PermissionTier,
    /// Hub-side operational switch: while `true` the Worker claims no new Tasks.
    pub draining: bool,
    /// Admin-set optional display name; never part of `worker.yaml`.
    pub name: Option<String>,
    pub inventory_json: Option<String>,
    pub last_seen_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub rotated_at_ms: Option<i64>,
}

impl WorkerRow {
    /// Approval as reported to clients: revocation always wins.
    pub fn status(&self) -> WorkerApprovalStatus {
        if self.revoked {
            WorkerApprovalStatus::Revoked
        } else {
            self.approval
        }
    }

    /// Whether the Hub may accept a new claim from this Worker.
    pub fn may_claim(&self) -> bool {
        !self.revoked && self.approval == WorkerApprovalStatus::Approved && !self.draining
    }

    /// The Worker's latest reported inventory, when it ever reported one.
    pub fn inventory(&self) -> Result<Option<WorkerInventory>, StoreError> {
        match &self.inventory_json {
            Some(raw) => Ok(Some(serde_json::from_str(raw)?)),
            None => Ok(None),
        }
    }
}

type RawWorker = (
    String,
    i64,
    String,
    String,
    i64,
    Option<String>,
    Option<String>,
    Option<i64>,
    i64,
    Option<i64>,
);

const SELECT_WORKERS: &str =
    "SELECT worker_id, revoked, approval, permission_tier, draining, name, \
     inventory_json, last_seen_at_ms, created_at_ms, rotated_at_ms FROM workers";

pub(crate) fn parse_approval(raw: &str) -> Result<WorkerApprovalStatus, StoreError> {
    match raw {
        "pending" => Ok(WorkerApprovalStatus::Pending),
        "approved" => Ok(WorkerApprovalStatus::Approved),
        other => Err(StoreError::corrupt(format!(
            "unknown stored worker approval {other}"
        ))),
    }
}

/// Parse the stored tier, failing closed on any value outside the Worker tiers.
///
/// A missing or corrupt tier must never widen authority, so it is a storage error
/// rather than a silent fallback to `worker` or `owner`.
pub(crate) fn parse_permission_tier(raw: &str) -> Result<PermissionTier, StoreError> {
    PermissionTier::parse(raw).ok_or_else(|| {
        StoreError::corrupt(format!(
            "stored worker permission tier {raw:?} is not worker or owner"
        ))
    })
}

fn to_worker_row(raw: RawWorker) -> Result<WorkerRow, StoreError> {
    Ok(WorkerRow {
        worker_id: stored_id("workers.worker_id", raw.0)?,
        revoked: raw.1 != 0,
        approval: parse_approval(&raw.2)?,
        permission_tier: parse_permission_tier(&raw.3)?,
        draining: raw.4 != 0,
        name: raw.5,
        inventory_json: raw.6,
        last_seen_at_ms: raw.7,
        created_at_ms: raw.8,
        rotated_at_ms: raw.9,
    })
}

pub fn load_worker(conn: &Connection, worker_id: &WorkerId) -> Result<WorkerRow, StoreError> {
    let sql = format!("{SELECT_WORKERS} WHERE worker_id = ?1");
    let raw = conn
        .query_row(&sql, params![worker_id.as_str()], |row| row.try_into())
        .optional()?
        .ok_or(StoreError::NotFound)?;
    to_worker_row(raw)
}

pub(crate) fn random_hex(len: usize) -> String {
    let mut bytes = vec![0u8; len];
    rand::thread_rng().fill_bytes(&mut bytes);
    hex(&bytes)
}

pub(crate) fn approval_str(approval: WorkerApprovalStatus) -> &'static str {
    match approval {
        WorkerApprovalStatus::Approved => "approved",
        // `revoked` is derived from its own column and never stored as an approval.
        WorkerApprovalStatus::Pending | WorkerApprovalStatus::Revoked => "pending",
    }
}

/// Every enrolled Worker row, ordered by `workerId`.
pub fn list_worker_rows(conn: &Connection) -> Result<Vec<WorkerRow>, StoreError> {
    let sql = format!("{SELECT_WORKERS} ORDER BY worker_id ASC");
    let mut stmt = conn.prepare(&sql)?;
    let workers = stmt.query_and_then([], |row| to_worker_row(row.try_into()?))?;
    workers.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn worker_reads_reject_invalid_stored_tier() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let worker_id = WorkerId::new("ZZZZZZZZZZZZZZZZ").unwrap();
        conn.execute(
            "INSERT INTO workers (worker_id, token_sha256, permission_tier, created_at_ms) \
             VALUES ('0000000000000001', 'first', 'worker', 0), (?1, 'second', 'invalid', 0)",
            [worker_id.as_str()],
        )
        .unwrap();

        for error in [
            load_worker(&conn, &worker_id).unwrap_err(),
            list_worker_rows(&conn).unwrap_err(),
        ] {
            assert!(matches!(error, StoreError::Sqlite(_)));
            assert!(error.to_string().contains("permission tier"));
        }
    }
}
