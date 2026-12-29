//! `Idempotency-Key` bookkeeping, kept inside the mutation's own transaction.

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use serde::Serialize;

use crate::error::StoreError;

const HEX: &[u8; 16] = b"0123456789abcdef";

/// `Idempotency-Key` rows are kept this long; no caller replays one this old.
pub const RETENTION_MS: i64 = 7 * 24 * 60 * 60 * 1_000;

/// A previously committed response replayed for a repeated `Idempotency-Key`.
pub struct IdempotencyHit {
    pub response_json: String,
}

/// Lowercase hex encoding of arbitrary bytes.
pub fn hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

/// Digest the canonical JSON of a request body so replays with different bodies conflict.
pub fn digest_request<T: Serialize>(request: &T) -> Result<String, StoreError> {
    Ok(protocol::sha256_hex(&serde_json::to_vec(request)?))
}

/// The effective idempotency caller namespace.
///
/// `caller` is a Worker id or the Admin coordinator scope from
/// [`crate::access::Coordinator::idempotency_caller`]: one CLI/API `credential_id`, the
/// shared Web-login scope, or one OAuth subject. The value is stored and looked up exactly.
/// A miss does not try `caller = 'admin'` or any other scope; that fallback would let one
/// credential replay another's receipt.
pub fn caller_scope(caller: &str) -> &str {
    caller
}

/// The caller-scoped identity of one idempotent operation: `(op, caller, key)`.
#[derive(Debug, Clone)]
pub struct IdempotencyScope<'a> {
    pub op: &'a str,
    pub caller: String,
    pub key: &'a str,
}

impl<'a> IdempotencyScope<'a> {
    /// Build the scope for `op`/`key` as seen by the effective caller.
    ///
    /// `caller` is the exact namespace from [`caller_scope`]. It is not rewritten, and
    /// [`check_idempotency`] will not consult a second caller when this one misses.
    pub fn new(op: &'a str, caller: &str, key: &'a str) -> Self {
        Self {
            op,
            caller: caller_scope(caller).to_owned(),
            key,
        }
    }
}

/// Return the stored response for `(op, caller, key)`, or fail when the same key carried
/// another request.
///
/// A missing row is a miss. This does not read a legacy `caller = 'admin'` row for a
/// credential-scoped key.
pub fn check_idempotency(
    tx: &Transaction<'_>,
    scope: IdempotencyScope<'_>,
    request_sha256: &str,
) -> Result<Option<IdempotencyHit>, StoreError> {
    let stored = tx
        .query_row(
            "SELECT request_sha256, response_json \
             FROM idempotency_keys WHERE op = ?1 AND caller = ?2 AND key = ?3",
            params![scope.op, scope.caller, scope.key],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )
        .optional()?;
    let Some((stored_sha256, response_json)) = stored else {
        return Ok(None);
    };
    if stored_sha256 != request_sha256 {
        return Err(StoreError::IdempotencyConflict);
    }
    Ok(Some(IdempotencyHit { response_json }))
}

/// Persist the committed response of a mutating request under its caller-scoped
/// `Idempotency-Key`.
pub fn record_idempotency(
    tx: &Transaction<'_>,
    scope: IdempotencyScope<'_>,
    request_sha256: &str,
    response_json: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    tx.execute(
        "INSERT INTO idempotency_keys (op, caller, key, request_sha256, \
         response_json, created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            scope.op,
            scope.caller,
            scope.key,
            request_sha256,
            response_json,
            now_ms
        ],
    )?;
    Ok(())
}

/// Delete keys that are older than `retention_ms` before `now_ms`.
///
/// Replaying a key only preserves a lost response, so a very old key has no remaining
/// caller; deleting it lets the same key re-apply as a fresh command instead of replays
/// that conflict on a different body. Returns how many rows were removed.
pub fn prune_idempotency_keys(
    conn: &Connection,
    now_ms: i64,
    retention_ms: i64,
) -> Result<usize, StoreError> {
    let cutoff = now_ms.saturating_sub(retention_ms);
    let removed = conn.execute(PRUNE_IDEMPOTENCY_SQL, params![cutoff])?;
    Ok(removed)
}

/// The idempotency prune statement; `idx_idempotency_keys_created` serves its age bound.
const PRUNE_IDEMPOTENCY_SQL: &str = "DELETE FROM idempotency_keys WHERE created_at_ms < ?1";

/// `EXPLAIN QUERY PLAN` for the idempotency-key prune.
///
/// Test-only performance guard: the retention sweep must use the age index.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_prune_idempotency_keys(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {PRUNE_IDEMPOTENCY_SQL}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_digest_matches_the_shared_sha256_hex() {
        let body = serde_json::json!({ "z": 1, "a": "x" });
        let encoded = serde_json::to_vec(&body).unwrap();
        assert_eq!(
            digest_request(&body).unwrap(),
            protocol::sha256_hex(&encoded)
        );
    }
}
