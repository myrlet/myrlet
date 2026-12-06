//! Device Authorization requests: creation, polling, redemption, listing, and retention.

use rusqlite::{params, Connection, Transaction};
use subtle::ConstantTimeEq;

use myrlet_protocol::{
    sha256_hex, AdminDeviceRequestSummary, DeviceAuthorizationResponse, DeviceTokenResponse,
    DEVICE_CREATION_RATE_PER_MINUTE, DEVICE_POLL_INTERVAL_SECONDS, DEVICE_REQUEST_LIFETIME_MS,
};

use crate::error::StoreError;
use crate::workers::random_hex;

use super::{CREDENTIAL_BYTES, DEVICE_CODE_BYTES};

/// Create one pending Device Authorization request, rate-limited Hub-wide.
pub fn create_device_request(
    conn: &Connection,
    verification_url: &str,
    now_ms: i64,
) -> Result<DeviceAuthorizationResponse, StoreError> {
    let cutoff = now_ms - 60_000;
    let recent: i64 = conn.query_row(
        "SELECT COUNT(*) FROM admin_device_requests WHERE created_at_ms > ?1",
        params![cutoff],
        |row| row.get(0),
    )?;
    if usize::try_from(recent).unwrap_or(usize::MAX) >= DEVICE_CREATION_RATE_PER_MINUTE {
        return Err(StoreError::RateLimited);
    }
    let device_code = random_hex(DEVICE_CODE_BYTES);
    let user_code = myrlet_protocol::random_user_code();
    let request_id = myrlet_protocol::random_request_id();
    let expires_at_ms = now_ms + DEVICE_REQUEST_LIFETIME_MS;
    conn.execute(
        "INSERT INTO admin_device_requests \
         (request_id, device_code_hash, user_code, status, created_at_ms, expires_at_ms) \
         VALUES (?1, ?2, ?3, 'pending', ?4, ?5)",
        params![
            request_id,
            sha256_hex(device_code.as_bytes()),
            user_code,
            now_ms,
            expires_at_ms,
        ],
    )?;
    Ok(DeviceAuthorizationResponse {
        request_id,
        device_code,
        user_code,
        verification_url: verification_url.to_string(),
        expires_at_ms,
        poll_interval_seconds: DEVICE_POLL_INTERVAL_SECONDS,
    })
}

/// One stored Device Authorization request, resolved by its device code.
struct MatchedRequest {
    request_id: String,
    status: String,
    expires_at_ms: i64,
}

/// Resolve the request whose device-code verifier matches, in constant time.
fn match_device_code(
    conn: &Connection,
    device_code: &str,
) -> Result<Option<MatchedRequest>, StoreError> {
    let presented = sha256_hex(device_code.as_bytes());
    let mut stmt = conn.prepare(
        "SELECT request_id, device_code_hash, status, expires_at_ms FROM admin_device_requests",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut matched = None;
    for row in rows {
        let (request_id, stored, status, expires_at_ms) = row?;
        let equal: bool = stored.as_bytes().ct_eq(presented.as_bytes()).into();
        if equal {
            matched = Some(MatchedRequest {
                request_id,
                status,
                expires_at_ms,
            });
        }
    }
    Ok(matched)
}

/// Poll or redeem one Device Authorization request.
///
/// Redemption issues a fresh Admin CLI credential and marks the request consumed in the
/// same transaction, so a second poll can never mint a second credential. Callers map the
/// error variants to `403` / `410` / `401`; a `pending` request is not an error.
pub fn redeem_device_code(
    conn: &mut Connection,
    hub_id: &str,
    device_code: &str,
    now_ms: i64,
) -> Result<DeviceTokenResponse, StoreError> {
    if device_code.is_empty() {
        return Err(StoreError::Unauthorized);
    }
    let tx = conn.transaction()?;
    let Some(request) = match_device_code(&tx, device_code)? else {
        return Err(StoreError::Unauthorized);
    };
    let expired = request.expires_at_ms <= now_ms;
    match request.status.as_str() {
        "denied" => return Err(StoreError::DeviceDenied),
        "consumed" => return Err(StoreError::DeviceConsumed),
        "approved" if expired => return Err(StoreError::DeviceExpired),
        "approved" => {}
        // A pending request past its expiry is terminal; the row is retained only so a
        // repeated poll can be distinguished from an unknown code.
        _ if expired => return Err(StoreError::DeviceExpired),
        _ => {
            return Ok(DeviceTokenResponse::Pending {
                poll_interval_seconds: DEVICE_POLL_INTERVAL_SECONDS,
            })
        }
    }
    let credential_id = myrlet_protocol::random_credential_id();
    let credential = random_hex(CREDENTIAL_BYTES);
    tx.execute(
        "INSERT INTO admin_credentials (credential_id, token_sha256, created_at_ms) \
         VALUES (?1, ?2, ?3)",
        params![credential_id, sha256_hex(credential.as_bytes()), now_ms],
    )?;
    tx.execute(
        "UPDATE admin_device_requests SET status = 'consumed' WHERE request_id = ?1",
        params![request.request_id],
    )?;
    tx.commit()?;
    Ok(DeviceTokenResponse::Approved {
        hub_id: hub_id.to_string(),
        credential_id,
        credential,
    })
}

/// Approve or deny one pending request; a non-pending or expired request is `NotFound`.
pub(crate) fn decide_device_request(
    tx: &Transaction<'_>,
    request_id: &str,
    approve: bool,
    now_ms: i64,
) -> Result<(), StoreError> {
    let target = if approve { "approved" } else { "denied" };
    let changed = tx.execute(
        "UPDATE admin_device_requests SET status = ?1 \
         WHERE request_id = ?2 AND status = 'pending' AND expires_at_ms > ?3",
        params![target, request_id, now_ms],
    )?;
    if changed == 0 {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

/// List pending, unexpired Device Authorization requests.
pub fn list_pending_device_requests(
    conn: &Connection,
    now_ms: i64,
) -> Result<Vec<AdminDeviceRequestSummary>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT request_id, user_code, created_at_ms, expires_at_ms \
         FROM admin_device_requests \
         WHERE status = 'pending' AND expires_at_ms > ?1 \
         ORDER BY created_at_ms ASC, request_id ASC",
    )?;
    let rows = stmt.query_map(params![now_ms], |row| {
        Ok(AdminDeviceRequestSummary {
            request_id: row.get(0)?,
            user_code: row.get(1)?,
            created_at_ms: row.get(2)?,
            expires_at_ms: row.get(3)?,
        })
    })?;
    let mut requests = Vec::new();
    for row in rows {
        requests.push(row?);
    }
    Ok(requests)
}

pub fn prune_device_requests(
    conn: &Connection,
    now_ms: i64,
    retention_ms: i64,
) -> Result<usize, StoreError> {
    let cutoff = now_ms - retention_ms;
    let removed = conn.execute(
        "DELETE FROM admin_device_requests WHERE expires_at_ms < ?1",
        params![cutoff],
    )?;
    Ok(removed)
}

/// Mark every outstanding request denied, so a pending or approved-but-unredeemed request
/// cannot restore access after a revoke-all.
pub(crate) fn invalidate_outstanding(tx: &Transaction<'_>) -> Result<(), StoreError> {
    tx.execute(
        "UPDATE admin_device_requests SET status = 'denied' \
         WHERE status IN ('pending', 'approved')",
        [],
    )?;
    Ok(())
}
