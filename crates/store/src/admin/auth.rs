//! Constant-time verification of remote Admin credentials.

use rusqlite::{Connection, OptionalExtension};
use subtle::ConstantTimeEq;

use myrlet_protocol::sha256_hex;

use crate::error::StoreError;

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
