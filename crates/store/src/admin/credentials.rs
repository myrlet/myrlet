//! Per-device Admin CLI credentials, the single shared Web login credential, and the
//! browser sessions issued after a successful Web login.

use rusqlite::{params, Connection, OptionalExtension, Transaction};

use protocol::{
    self_identifying_credential, sha256_hex, validate_admin_credential_label,
    AdminCredentialSummary, ApiCredentialTier, HubEventEnvelope, IssueAdminCredentialResponse,
};

use crate::error::StoreError;
use crate::events::invalidation;
use crate::workers::random_hex;

use super::{
    EVENT_ADMIN_CREDENTIAL_ISSUED, EVENT_ADMIN_CREDENTIAL_REVOKED, EVENT_ADMIN_WEB_TOKEN_CHANGED,
};

pub fn list_admin_credentials(
    conn: &Connection,
) -> Result<Vec<AdminCredentialSummary>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT credential_id, tier, label, created_at_ms FROM admin_credentials \
         ORDER BY created_at_ms DESC, credential_id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, Option<String>>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut credentials = Vec::new();
    for row in rows {
        let (credential_id, raw_tier, label, created_at_ms) = row?;
        let tier = ApiCredentialTier::parse(&raw_tier)
            .ok_or_else(|| StoreError::corrupt("stored credential tier is invalid"))?;
        credentials.push(AdminCredentialSummary {
            credential_id,
            tier,
            label,
            created_at_ms,
        });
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
    Ok(Some(invalidation(
        EVENT_ADMIN_CREDENTIAL_REVOKED,
        serde_json::json!({ "credentialId": credential_id }),
        now_ms,
    )))
}

/// Write or clear the single Web login credential verifier, emitting its invalidation.
///
/// Every previously issued browser session is deleted in the same transaction, so the old
/// cookie is rejected on its next request regardless of whether the credential was a
/// randomly generated token or an operator-chosen passphrase.
fn write_web_credential(
    tx: &Transaction<'_>,
    verifier: Option<&str>,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    tx.execute(
        "UPDATE hub_settings SET web_admin_token_hash = ?1 WHERE singleton = 1",
        params![verifier],
    )?;
    tx.execute("DELETE FROM web_admin_sessions", [])?;
    Ok(invalidation(
        EVENT_ADMIN_WEB_TOKEN_CHANGED,
        serde_json::json!({}),
        now_ms,
    ))
}

/// Read the provisioned Web login credential verifier, if any.
fn current_web_verifier(conn: &Connection) -> Result<Option<String>, StoreError> {
    let stored: Option<Option<String>> = conn
        .query_row(
            "SELECT web_admin_token_hash FROM hub_settings WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stored.flatten())
}

/// Issue one new per-device Admin CLI credential. The secret is generated once and returned
/// once; only its SHA-256 verifier is stored. Issuance is an authenticated Admin operation
/// distinct from rotating the shared Web login credential.
pub fn issue_admin_credential(
    conn: &mut Connection,
    now_ms: i64,
) -> Result<(IssueAdminCredentialResponse, HubEventEnvelope), StoreError> {
    issue_admin_credential_with(conn, now_ms, ApiCredentialTier::Admin, None)
}

/// Issue one new per-device CLI/API credential with an explicit server-stored tier and
/// optional display label. Only the secret portion's SHA-256 verifier is stored.
pub fn issue_admin_credential_with(
    conn: &mut Connection,
    now_ms: i64,
    tier: ApiCredentialTier,
    label: Option<String>,
) -> Result<(IssueAdminCredentialResponse, HubEventEnvelope), StoreError> {
    validate_admin_credential_label(label.as_deref()).map_err(StoreError::invalid)?;
    let credential_id = protocol::random_credential_id();
    let secret = random_hex(super::CREDENTIAL_BYTES);
    let credential = self_identifying_credential(&credential_id, &secret);
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO admin_credentials \
         (credential_id, token_sha256, tier, label, created_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            credential_id,
            sha256_hex(secret.as_bytes()),
            tier.as_str(),
            label,
            now_ms
        ],
    )?;
    let event = invalidation(
        EVENT_ADMIN_CREDENTIAL_ISSUED,
        serde_json::json!({ "credentialId": credential_id }),
        now_ms,
    );
    tx.commit()?;
    Ok((
        IssueAdminCredentialResponse {
            credential_id,
            credential,
            tier,
            label,
        },
        event,
    ))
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

/// Replace the Web login credential with a fresh random Web Admin Token (Admin CLI path);
/// requires one to be provisioned. This also switches a passphrase installation back to
/// token mode and invalidates every browser session.
pub fn rotate_web_admin_token(
    conn: &mut Connection,
    now_ms: i64,
) -> Result<(String, HubEventEnvelope), StoreError> {
    if current_web_verifier(conn)?.is_none() {
        return Err(StoreError::WebAdminTokenNotProvisioned);
    }
    let token = random_hex(protocol::WEB_ADMIN_TOKEN_BYTES);
    let tx = conn.transaction()?;
    let event = write_web_credential(&tx, Some(&sha256_hex(token.as_bytes())), now_ms)?;
    tx.commit()?;
    Ok((token, event))
}

/// Create or rotate the Web Admin Token from Local Root.
pub fn set_web_admin_token(
    conn: &mut Connection,
    create_only: bool,
    now_ms: i64,
) -> Result<(String, HubEventEnvelope), StoreError> {
    let existing = current_web_verifier(conn)?;
    guard_credential_write(create_only, existing.is_some())?;
    let token = random_hex(protocol::WEB_ADMIN_TOKEN_BYTES);
    let tx = conn.transaction()?;
    let event = write_web_credential(&tx, Some(&sha256_hex(token.as_bytes())), now_ms)?;
    tx.commit()?;
    Ok((token, event))
}

/// Create or rotate the operator-chosen Web login passphrase from its derived verifier.
///
/// The CLI derives the verifier; the Hub never receives or stores the passphrase itself.
pub fn set_web_admin_password(
    conn: &mut Connection,
    verifier: &str,
    create_only: bool,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    if !protocol::is_password_verifier(verifier) {
        return Err(StoreError::invalid(
            "the Web login password verifier is malformed",
        ));
    }
    let existing = current_web_verifier(conn)?;
    guard_credential_write(create_only, existing.is_some())?;
    let tx = conn.transaction()?;
    let event = write_web_credential(&tx, Some(verifier), now_ms)?;
    tx.commit()?;
    Ok(event)
}

/// Enforce that initial creation requires an empty slot and rotation requires an existing
/// credential. A rotation may switch the credential between token and passphrase modes.
fn guard_credential_write(create_only: bool, exists: bool) -> Result<(), StoreError> {
    match (create_only, exists) {
        (true, true) => Err(StoreError::WebAdminCredentialExists),
        (false, false) => Err(StoreError::WebAdminTokenNotProvisioned),
        _ => Ok(()),
    }
}

/// Issue one opaque random browser session after a successful Web login.
///
/// `expected_verifier` is the stored verifier the login just validated. The session is
/// inserted only when the stored credential is still byte-identical, so a rotation that
/// commits between verification and session creation cannot leave a stale session behind.
pub fn create_web_admin_session(
    conn: &mut Connection,
    expected_verifier: &str,
    now_ms: i64,
) -> Result<Option<String>, StoreError> {
    if current_web_verifier(conn)?.as_deref() != Some(expected_verifier) {
        return Ok(None);
    }
    let session = random_hex(protocol::WEB_ADMIN_TOKEN_BYTES);
    let tx = conn.transaction()?;
    tx.execute(
        "INSERT INTO web_admin_sessions (session_sha256, created_at_ms) VALUES (?1, ?2)",
        params![sha256_hex(session.as_bytes()), now_ms],
    )?;
    tx.commit()?;
    Ok(Some(session))
}

/// End one browser session server-side; used by logout after the Origin check.
///
/// When a session actually existed, the same transaction commits
/// `admin.web_token_changed` so Admin SSE streams revalidate promptly: the deleted
/// session's streams close, while every other session revalidates successfully.
pub fn delete_web_admin_session(
    conn: &mut Connection,
    session: &str,
    now_ms: i64,
) -> Result<(bool, Option<HubEventEnvelope>), StoreError> {
    if session.is_empty() {
        return Ok((false, None));
    }
    let tx = conn.transaction()?;
    let deleted = tx.execute(
        "DELETE FROM web_admin_sessions WHERE session_sha256 = ?1",
        params![sha256_hex(session.as_bytes())],
    )?;
    if deleted == 0 {
        tx.commit()?;
        return Ok((false, None));
    }
    let event = invalidation(EVENT_ADMIN_WEB_TOKEN_CHANGED, serde_json::json!({}), now_ms);
    tx.commit()?;
    Ok((true, Some(event)))
}

/// Revoke every remote Admin CLI credential and clear the Web Admin Token.
///
/// Worker credentials and Local Root are untouched.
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
    let mut events = Vec::new();
    for credential_id in credential_ids {
        events.push(invalidation(
            EVENT_ADMIN_CREDENTIAL_REVOKED,
            serde_json::json!({ "credentialId": credential_id }),
            now_ms,
        ));
    }
    events.push(write_web_credential(&tx, None, now_ms)?);
    tx.commit()?;
    Ok(events)
}
