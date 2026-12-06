//! Admin credential lifecycle: Device Authorization, per-device Admin CLI credentials, and
//! the single Web Admin Token (`authorization.md#admin-credential-lifecycle`).
//!
//! Every mutation runs inside the existing single writer transaction, so approval,
//! denial, expiry, redemption, revocation, and rotation are serialized. Only SHA-256
//! verifiers are stored; no plaintext secret ever reaches the database.

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use subtle::ConstantTimeEq;

use myrlet_protocol::{
    sha256_hex, AdminCredentialSummary, AdminDeviceRequestSummary, DeviceAuthorizationResponse,
    DeviceTokenResponse, HubEventEnvelope, LocalAdminCommand, LocalAdminReply,
    DEVICE_CREATION_RATE_PER_MINUTE, DEVICE_POLL_INTERVAL_SECONDS, DEVICE_REQUEST_LIFETIME_MS,
    DEVICE_TERMINAL_RETENTION_MS,
};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::workers::random_hex;

pub const EVENT_ADMIN_CREDENTIAL_REVOKED: &str = "admin.credential_revoked";
pub const EVENT_ADMIN_WEB_TOKEN_CHANGED: &str = "admin.web_token_changed";

const CREDENTIAL_BYTES: usize = myrlet_protocol::ADMIN_CREDENTIAL_BYTES;
const DEVICE_CODE_BYTES: usize = myrlet_protocol::ADMIN_DEVICE_CODE_BYTES;

/// Waiting Device Authorization request lifetime, fixed.
pub fn request_lifetime_ms() -> i64 {
    DEVICE_REQUEST_LIFETIME_MS
}

/// Terminal-request retention after the original expiry, fixed.
pub fn terminal_retention_ms() -> i64 {
    DEVICE_TERMINAL_RETENTION_MS
}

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
fn decide_device_request(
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

/// List issued Admin CLI credentials, newest first.
pub fn list_admin_credentials(
    conn: &Connection,
) -> Result<Vec<AdminCredentialSummary>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT credential_id, created_at_ms FROM admin_credentials \
         ORDER BY created_at_ms DESC, credential_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(AdminCredentialSummary {
            credential_id: row.get(0)?,
            created_at_ms: row.get(1)?,
        })
    })?;
    let mut credentials = Vec::new();
    for row in rows {
        credentials.push(row?);
    }
    Ok(credentials)
}

/// Delete one Admin CLI credential row and emit its invalidation.
fn delete_credential(
    tx: &Transaction<'_>,
    credential_id: &str,
    now_ms: i64,
) -> Result<Option<HubEventEnvelope>, StoreError> {
    let deleted = tx.execute(
        "DELETE FROM admin_credentials WHERE credential_id = ?1",
        params![credential_id],
    )?;
    if deleted == 0 {
        return Ok(None);
    }
    Ok(Some(insert_event(
        tx,
        EVENT_ADMIN_CREDENTIAL_REVOKED,
        &serde_json::json!({ "credentialId": credential_id }),
        now_ms,
    )?))
}

/// Write or clear the single Web Admin Token verifier, emitting its invalidation.
fn write_web_token(
    tx: &Transaction<'_>,
    token_hash: Option<&str>,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    tx.execute(
        "UPDATE hub_settings SET web_admin_token_hash = ?1 WHERE singleton = 1",
        params![token_hash],
    )?;
    insert_event(
        tx,
        EVENT_ADMIN_WEB_TOKEN_CHANGED,
        &serde_json::json!({}),
        now_ms,
    )
}

/// Revoke one Admin CLI credential by ID, refusing to revoke the caller's own.
pub fn revoke_admin_credential(
    conn: &mut Connection,
    credential_id: &str,
    own_credential_id: Option<&str>,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    if own_credential_id == Some(credential_id) {
        return Err(StoreError::CannotRevokeOwnCredential);
    }
    let tx = conn.transaction()?;
    let Some(event) = delete_credential(&tx, credential_id, now_ms)? else {
        return Err(StoreError::NotFound);
    };
    tx.commit()?;
    Ok(event)
}

/// Replace the Web Admin Token (Admin CLI path); requires one to be provisioned.
pub fn rotate_web_admin_token(
    conn: &mut Connection,
    now_ms: i64,
) -> Result<(String, HubEventEnvelope), StoreError> {
    let provisioned: Option<Option<String>> = conn
        .query_row(
            "SELECT web_admin_token_hash FROM hub_settings WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(Some(_)) = provisioned else {
        return Err(StoreError::WebAdminTokenNotProvisioned);
    };
    let token = random_hex(myrlet_protocol::WEB_ADMIN_TOKEN_BYTES);
    let tx = conn.transaction()?;
    let event = write_web_token(&tx, Some(&sha256_hex(token.as_bytes())), now_ms)?;
    tx.commit()?;
    Ok((token, event))
}

/// Create or rotate the Web Admin Token from Local Root.
pub fn set_web_admin_token(
    conn: &mut Connection,
    create_only: bool,
    now_ms: i64,
) -> Result<(String, HubEventEnvelope), StoreError> {
    if create_only {
        let existing: Option<Option<String>> = conn
            .query_row(
                "SELECT web_admin_token_hash FROM hub_settings WHERE singleton = 1",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if matches!(existing, Some(Some(_))) {
            return Err(StoreError::WebAdminTokenNotProvisioned);
        }
    }
    let token = random_hex(myrlet_protocol::WEB_ADMIN_TOKEN_BYTES);
    let tx = conn.transaction()?;
    let event = write_web_token(&tx, Some(&sha256_hex(token.as_bytes())), now_ms)?;
    tx.commit()?;
    Ok((token, event))
}

/// Revoke every remote Admin CLI credential and clear the Web Admin Token.
///
/// Pending Device Authorization requests are invalidated too, so a previously approved but
/// unredeemed request cannot restore access. Worker credentials and Local Root are untouched.
pub fn revoke_all_admin_credentials(
    conn: &mut Connection,
    now_ms: i64,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    let credential_ids: Vec<String> = {
        let mut stmt = tx.prepare("SELECT credential_id FROM admin_credentials")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        rows.collect::<Result<_, _>>()?
    };
    tx.execute("DELETE FROM admin_credentials", [])?;
    // An approved-but-unredeemed request is still a way back in, so it is invalidated
    // with the pending ones. Denied and consumed rows already grant nothing.
    tx.execute(
        "UPDATE admin_device_requests SET status = 'denied' \
         WHERE status IN ('pending', 'approved')",
        [],
    )?;
    let mut events = Vec::new();
    for credential_id in credential_ids {
        events.push(insert_event(
            &tx,
            EVENT_ADMIN_CREDENTIAL_REVOKED,
            &serde_json::json!({ "credentialId": credential_id }),
            now_ms,
        )?);
    }
    events.push(write_web_token(&tx, None, now_ms)?);
    tx.commit()?;
    Ok(events)
}

/// Delete terminal Device Authorization requests past their retention deadline.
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

/// One authenticated remote Admin credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedAdmin {
    /// `None` for the Web Admin Token, `Some` for a per-device CLI credential.
    pub credential_id: Option<String>,
}

/// Authenticate an Admin CLI bearer credential in constant time.
pub fn authenticate_admin_bearer(
    conn: &Connection,
    token: &str,
) -> Result<Option<AuthenticatedAdmin>, StoreError> {
    if token.is_empty() {
        return Ok(None);
    }
    let presented = sha256_hex(token.as_bytes());
    let mut stmt = conn.prepare("SELECT credential_id, token_sha256 FROM admin_credentials")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut matched = None;
    for row in rows {
        let (credential_id, stored) = row?;
        let equal: bool = stored.as_bytes().ct_eq(presented.as_bytes()).into();
        if equal {
            matched = Some(AuthenticatedAdmin {
                credential_id: Some(credential_id),
            });
        }
    }
    Ok(matched)
}

/// Verify the Web Admin Token in constant time; `None` when unprovisioned or wrong.
pub fn authenticate_web_token(
    conn: &Connection,
    token: &str,
) -> Result<Option<AuthenticatedAdmin>, StoreError> {
    if token.is_empty() {
        return Ok(None);
    }
    let stored: Option<Option<String>> = conn
        .query_row(
            "SELECT web_admin_token_hash FROM hub_settings WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let Some(Some(stored)) = stored else {
        return Ok(None);
    };
    let presented = sha256_hex(token.as_bytes());
    let equal: bool = stored.as_bytes().ct_eq(presented.as_bytes()).into();
    Ok(equal.then_some(AuthenticatedAdmin {
        credential_id: None,
    }))
}

/// Whether any remote Admin credential currently grants access.
pub fn has_remote_admin(conn: &Connection) -> Result<bool, StoreError> {
    let credentials: i64 = conn.query_row("SELECT COUNT(*) FROM admin_credentials", [], |row| {
        row.get(0)
    })?;
    if credentials > 0 {
        return Ok(true);
    }
    let web: Option<Option<String>> = conn
        .query_row(
            "SELECT web_admin_token_hash FROM hub_settings WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(matches!(web, Some(Some(_))))
}

/// Execute one Hub-local Root operation. The caller has already verified the peer identity.
pub fn run_local_admin(
    conn: &mut Connection,
    command: &LocalAdminCommand,
    now_ms: i64,
) -> Result<(LocalAdminReply, Vec<HubEventEnvelope>), StoreError> {
    let mut events = Vec::new();
    let mut reply = LocalAdminReply::ok(command, "");
    match command {
        LocalAdminCommand::DeviceRequestsList => {
            reply.requests = list_pending_device_requests(conn, now_ms)?;
            reply.message = "pending device requests".to_string();
        }
        LocalAdminCommand::DeviceRequestApprove { request_id } => {
            let tx = conn.transaction()?;
            decide_device_request(&tx, request_id, true, now_ms)?;
            tx.commit()?;
            reply.message = "approved".to_string();
        }
        LocalAdminCommand::DeviceRequestDeny { request_id } => {
            let tx = conn.transaction()?;
            decide_device_request(&tx, request_id, false, now_ms)?;
            tx.commit()?;
            reply.message = "denied".to_string();
        }
        LocalAdminCommand::CredentialsList => {
            reply.credentials = list_admin_credentials(conn)?;
            reply.message = "admin credentials".to_string();
        }
        LocalAdminCommand::CredentialRevoke { credential_id } => {
            let tx = conn.transaction()?;
            let event =
                delete_credential(&tx, credential_id, now_ms)?.ok_or(StoreError::NotFound)?;
            tx.commit()?;
            events.push(event);
            reply.message = "revoked".to_string();
        }
        LocalAdminCommand::RevokeAll => {
            events = revoke_all_admin_credentials(conn, now_ms)?;
            reply.message = "revoked all remote admin credentials".to_string();
        }
        LocalAdminCommand::WebTokenCreate | LocalAdminCommand::WebTokenRotate => {
            let create_only = matches!(command, LocalAdminCommand::WebTokenCreate);
            let (token, event) = set_web_admin_token(conn, create_only, now_ms)?;
            events.push(event);
            reply.web_admin_token = Some(token);
            reply.message = "web admin token issued; store it now, it is not shown again".into();
        }
    }
    Ok((reply, events))
}
