//! Constant-time verification of remote Admin credentials.

use rusqlite::{Connection, OptionalExtension};
use subtle::ConstantTimeEq;

use myrlet_protocol::sha256_hex;

use crate::error::StoreError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthenticatedAdmin {
    /// `None` for the shared Web credential, `Some` for a per-device CLI credential.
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

/// Read the one stored Web login credential verifier, if provisioned.
///
/// The value is a legacy SHA-256 token hash or an encoded PBKDF2 passphrase verifier. The
/// caller verifies a presented secret against it outside the single-writer transaction,
/// because a costed passphrase verifier must not block every other Hub write.
pub fn web_credential_verifier(conn: &Connection) -> Result<Option<String>, StoreError> {
    let stored: Option<Option<String>> = conn
        .query_row(
            "SELECT web_admin_token_hash FROM hub_settings WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    Ok(match stored {
        Some(Some(verifier)) => Some(verifier),
        _ => None,
    })
}

/// Authenticate one opaque browser session credential in constant time.
///
/// Sessions are high-entropy random values; the row holds only their SHA-256 verifier.
/// Rotation or clearance deletes every row, so an old cookie stops authenticating at once.
pub fn authenticate_web_session(
    conn: &Connection,
    session: &str,
) -> Result<Option<AuthenticatedAdmin>, StoreError> {
    if session.is_empty() {
        return Ok(None);
    }
    let presented = sha256_hex(session.as_bytes());
    let mut stmt = conn.prepare("SELECT session_sha256 FROM web_admin_sessions")?;
    let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
    let mut matched = false;
    for row in rows {
        let stored = row?;
        let equal: bool = stored.as_bytes().ct_eq(presented.as_bytes()).into();
        matched |= equal;
    }
    Ok(matched.then_some(AuthenticatedAdmin {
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
    Ok(web_credential_verifier(conn)?.is_some())
}
