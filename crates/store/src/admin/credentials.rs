//! Per-device Admin CLI credentials and the single Web Admin Token.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use myrlet_protocol::{sha256_hex, AdminCredentialSummary, HubEventEnvelope};

use crate::error::StoreError;
use crate::events::insert_event;
use crate::workers::random_hex;

use super::device::invalidate_outstanding;
use super::{EVENT_ADMIN_CREDENTIAL_REVOKED, EVENT_ADMIN_WEB_TOKEN_CHANGED};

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
pub(crate) fn delete_credential(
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
    invalidate_outstanding(&tx)?;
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
