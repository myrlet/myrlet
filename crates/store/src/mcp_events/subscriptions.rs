//! Durable MCP Events subscription state and encrypted signing-key ownership.

use protocol::{
    EventFilter, EventName, EventPrincipalKind, WebhookSigningKey, MAX_EVENT_SUBSCRIPTIONS,
    MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL,
};
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::StoreError;
use crate::mcp_events_crypto::EventSecretKeyring;

/// Input used to create or refresh one deterministic subscription.
pub struct NewSubscription {
    pub id: String,
    pub principal_kind: EventPrincipalKind,
    pub principal_id: String,
    pub event_name: EventName,
    pub filter: EventFilter,
    pub callback_url: String,
    pub signing_key: WebhookSigningKey,
    pub expires_at_ms: i64,
}

/// Stored subscription state without its encrypted signing key.
#[derive(Debug, Clone)]
pub struct StoredSubscription {
    pub id: String,
    pub principal_kind: EventPrincipalKind,
    pub principal_id: String,
    pub event_name: EventName,
    pub filter: EventFilter,
    pub callback_url: String,
    pub expires_at_ms: i64,
    pub revoked_at_ms: Option<i64>,
    pub secret_version: i64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl StoredSubscription {
    /// Whether the subscription is active at `now_ms`.
    pub fn is_active(&self, now_ms: i64) -> bool {
        self.revoked_at_ms.is_none() && self.expires_at_ms > now_ms
    }
}

/// Load one subscription's non-secret state.
pub(crate) fn load_subscription(
    conn: &Connection,
    id: &str,
) -> Result<Option<StoredSubscription>, StoreError> {
    let raw: Option<RawSubscription> = conn
        .query_row(
            "SELECT id, principal_kind, principal_id, event_name, filter_json, callback_url, \
             expires_at_ms, revoked_at_ms, secret_version, created_at_ms, updated_at_ms \
             FROM mcp_event_subscriptions WHERE id = ?1",
            params![id],
            read_subscription,
        )
        .optional()?;
    raw.map(decode_subscription).transpose()
}

pub(super) type RawSubscription = (
    String,
    String,
    String,
    String,
    String,
    String,
    i64,
    Option<i64>,
    i64,
    i64,
    i64,
);

pub(super) fn read_subscription(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawSubscription> {
    row.try_into()
}

pub(super) fn decode_subscription(raw: RawSubscription) -> Result<StoredSubscription, StoreError> {
    let (
        id,
        principal_kind_raw,
        principal_id,
        event_name_raw,
        filter_json,
        callback_url,
        expires_at_ms,
        revoked_at_ms,
        secret_version,
        created_at_ms,
        updated_at_ms,
    ) = raw;
    let principal_kind = EventPrincipalKind::parse(&principal_kind_raw)
        .ok_or_else(|| StoreError::corrupt("stored MCP Events principal kind is unknown"))?;
    let event_name = EventName::parse(&event_name_raw)
        .ok_or_else(|| StoreError::corrupt("stored MCP Events event name is unknown"))?;
    let filter: EventFilter = serde_json::from_str(&filter_json)
        .map_err(|_| StoreError::corrupt("stored MCP Events filter is not valid JSON"))?;
    Ok(StoredSubscription {
        id,
        principal_kind,
        principal_id,
        event_name,
        filter,
        callback_url,
        expires_at_ms,
        revoked_at_ms,
        secret_version,
        created_at_ms,
        updated_at_ms,
    })
}

/// Load one subscription with its opened signing key when decryptable.
pub(crate) fn load_subscription_with_key(
    conn: &Connection,
    id: &str,
    keyring: &EventSecretKeyring,
) -> Result<Option<(StoredSubscription, Option<WebhookSigningKey>)>, StoreError> {
    let raw: Option<(RawSubscription, Vec<u8>, Vec<u8>)> = conn
        .query_row(
            "SELECT id, principal_kind, principal_id, event_name, filter_json, callback_url, \
             expires_at_ms, revoked_at_ms, secret_version, created_at_ms, updated_at_ms, \
             secret_nonce, secret_ciphertext \
             FROM mcp_event_subscriptions WHERE id = ?1",
            params![id],
            |row| {
                let subscription = read_subscription(row)?;
                Ok((subscription, row.get(11)?, row.get(12)?))
            },
        )
        .optional()?;
    let Some((raw, nonce, ciphertext)) = raw else {
        return Ok(None);
    };
    let subscription = decode_subscription(raw)?;
    let signing_key = keyring
        .open(&nonce, &ciphertext, &subscription.id)
        .ok()
        .and_then(|bytes| WebhookSigningKey::from_bytes(bytes).ok());
    Ok(Some((subscription, signing_key)))
}

/// Load every active subscription registered for one event name.
pub(crate) fn load_subscriptions_for_event(
    conn: &Connection,
    event_name: EventName,
    now_ms: i64,
) -> Result<Vec<StoredSubscription>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, principal_kind, principal_id, event_name, filter_json, callback_url, \
         expires_at_ms, revoked_at_ms, secret_version, created_at_ms, updated_at_ms \
         FROM mcp_event_subscriptions \
         WHERE event_name = ?1 AND revoked_at_ms IS NULL AND expires_at_ms > ?2 \
         ORDER BY id ASC",
    )?;
    let rows = stmt.query_map(params![event_name.as_str(), now_ms], read_subscription)?;
    let mut subscriptions = Vec::new();
    for row in rows {
        subscriptions.push(decode_subscription(row?)?);
    }
    Ok(subscriptions)
}

/// Create, refresh, or reactivate one deterministic subscription and seal its signing key.
///
/// An active subscription with the same key only refreshes its expiry. A new key (or a
/// reactivation after unsubscribe) replaces the sealed key and bumps `secret_version`, so
/// the Hub re-runs the callback challenge.
/// Row tuple `(revoked_at_ms, version_or_expiry, nonce, ciphertext)` for one stored key.
type SecretRow = (Option<i64>, i64, Vec<u8>, Vec<u8>);
/// Row tuple `(revoked_at_ms, expires_at_ms, secret_version, nonce, ciphertext)` read by upsert.
type UpsertSubscriptionRow = (Option<i64>, i64, i64, Vec<u8>, Vec<u8>);

/// Reject a new active identity when either fixed subscription cap is full.
pub(crate) fn ensure_subscription_capacity(
    conn: &Connection,
    principal_kind: EventPrincipalKind,
    principal_id: &str,
    now_ms: i64,
) -> Result<(), StoreError> {
    let global: i64 = conn.query_row(
        "SELECT COUNT(*) FROM (\
         SELECT 1 FROM mcp_event_subscriptions \
         WHERE revoked_at_ms IS NULL AND expires_at_ms > ?1 \
         LIMIT ?2\
         ) AS active",
        params![now_ms, MAX_EVENT_SUBSCRIPTIONS as i64],
        |row| row.get(0),
    )?;
    if global >= MAX_EVENT_SUBSCRIPTIONS as i64 {
        return Err(StoreError::EventSubscriptionLimitExceeded {
            max: MAX_EVENT_SUBSCRIPTIONS,
        });
    }
    let per_principal: i64 = conn.query_row(
        "SELECT COUNT(*) FROM (\
         SELECT 1 FROM mcp_event_subscriptions \
         WHERE principal_kind = ?1 AND principal_id = ?2 \
         AND revoked_at_ms IS NULL AND expires_at_ms > ?3 \
         LIMIT ?4\
         ) AS active",
        params![
            principal_kind.as_str(),
            principal_id,
            now_ms,
            MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL as i64
        ],
        |row| row.get(0),
    )?;
    if per_principal >= MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL as i64 {
        return Err(StoreError::EventSubscriptionLimitExceeded {
            max: MAX_EVENT_SUBSCRIPTIONS_PER_PRINCIPAL,
        });
    }
    Ok(())
}

pub(crate) fn upsert_subscription(
    conn: &mut Connection,
    input: &NewSubscription,
    keyring: &EventSecretKeyring,
    now_ms: i64,
) -> Result<StoredSubscription, StoreError> {
    let tx = conn.transaction()?;
    let existing: Option<UpsertSubscriptionRow> = tx
        .query_row(
            "SELECT revoked_at_ms, expires_at_ms, secret_version, secret_nonce, secret_ciphertext \
             FROM mcp_event_subscriptions WHERE id = ?1",
            params![input.id],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
        .optional()?;
    let existing_active = matches!(
        existing.as_ref(),
        Some((None, expires_at_ms, _, _, _)) if *expires_at_ms > now_ms
    );
    if !existing_active {
        ensure_subscription_capacity(&tx, input.principal_kind, &input.principal_id, now_ms)?;
    }
    match existing {
        Some((None, _expires_at_ms, version, nonce, ciphertext)) => {
            let stored_key = keyring
                .open(&nonce, &ciphertext, &input.id)
                .ok()
                .and_then(|bytes| WebhookSigningKey::from_bytes(bytes).ok());
            if stored_key
                .as_ref()
                .is_some_and(|stored| stored.matches(&input.signing_key))
            {
                tx.execute(
                    "UPDATE mcp_event_subscriptions SET expires_at_ms = ?1, updated_at_ms = ?2 \
                     WHERE id = ?3",
                    params![input.expires_at_ms, now_ms, input.id],
                )?;
            } else {
                let (nonce, ciphertext) = keyring.seal(input.signing_key.bytes(), &input.id)?;
                tx.execute(
                    "UPDATE mcp_event_subscriptions SET secret_nonce = ?1, secret_ciphertext = ?2, \
                     secret_version = ?3, expires_at_ms = ?4, updated_at_ms = ?5 WHERE id = ?6",
                    params![
                        nonce,
                        ciphertext,
                        version + 1,
                        input.expires_at_ms,
                        now_ms,
                        input.id
                    ],
                )?;
            }
        }
        Some((Some(_), _expires_at_ms, version, _nonce, _ciphertext)) => {
            let (nonce, ciphertext) = keyring.seal(input.signing_key.bytes(), &input.id)?;
            tx.execute(
                "UPDATE mcp_event_subscriptions SET secret_nonce = ?1, secret_ciphertext = ?2, \
                 secret_version = ?3, expires_at_ms = ?4, updated_at_ms = ?5, revoked_at_ms = NULL \
                 WHERE id = ?6",
                params![
                    nonce,
                    ciphertext,
                    version + 1,
                    input.expires_at_ms,
                    now_ms,
                    input.id
                ],
            )?;
        }
        None => {
            let (nonce, ciphertext) = keyring.seal(input.signing_key.bytes(), &input.id)?;
            tx.execute(
                "INSERT INTO mcp_event_subscriptions \
                 (id, principal_kind, principal_id, event_name, filter_json, callback_url, \
                  secret_nonce, secret_ciphertext, secret_version, created_at_ms, updated_at_ms, \
                  expires_at_ms, revoked_at_ms) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1, ?9, ?9, ?10, NULL)",
                params![
                    input.id,
                    input.principal_kind.as_str(),
                    input.principal_id,
                    input.event_name.as_str(),
                    input.filter.canonical_json(),
                    input.callback_url,
                    nonce,
                    ciphertext,
                    now_ms,
                    input.expires_at_ms
                ],
            )?;
        }
    }
    tx.commit()?;
    load_subscription(conn, &input.id)?
        .ok_or_else(|| StoreError::internal("MCP Events subscription missing after upsert"))
}

/// Whether an active subscription already holds the exact presented signing key.
///
/// Used only to decide whether a refresh needs a new callback challenge; the answer never
/// exposes the stored key.
pub(crate) fn subscription_secret_matches(
    conn: &Connection,
    id: &str,
    presented: &WebhookSigningKey,
    keyring: &EventSecretKeyring,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let stored: Option<SecretRow> = conn
        .query_row(
            "SELECT revoked_at_ms, expires_at_ms, secret_nonce, secret_ciphertext \
             FROM mcp_event_subscriptions WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((revoked_at_ms, expires_at_ms, nonce, ciphertext)) = stored else {
        return Ok(false);
    };
    if revoked_at_ms.is_some() || expires_at_ms <= now_ms {
        return Ok(false);
    }
    let Ok(bytes) = keyring.open(&nonce, &ciphertext, id) else {
        return Ok(false);
    };
    Ok(WebhookSigningKey::from_bytes(bytes)
        .ok()
        .is_some_and(|stored| stored.matches(presented)))
}

/// List every stored subscription, including revoked and expired rows, in id order.
pub(crate) fn list_subscriptions(conn: &Connection) -> Result<Vec<StoredSubscription>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, principal_kind, principal_id, event_name, filter_json, callback_url, \
         expires_at_ms, revoked_at_ms, secret_version, created_at_ms, updated_at_ms \
         FROM mcp_event_subscriptions ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], read_subscription)?;
    let mut subscriptions = Vec::new();
    for row in rows {
        subscriptions.push(decode_subscription(row?)?);
    }
    Ok(subscriptions)
}

/// Admin revocation by subscription id. `None` means the id does not exist; `Some(false)`
/// means it was already revoked.
pub(crate) fn revoke_subscription_by_id(
    conn: &Connection,
    id: &str,
    now_ms: i64,
) -> Result<Option<bool>, StoreError> {
    let changed = conn.execute(
        "UPDATE mcp_event_subscriptions SET revoked_at_ms = ?1, updated_at_ms = ?1 \
         WHERE id = ?2 AND revoked_at_ms IS NULL",
        params![now_ms, id],
    )?;
    if changed > 0 {
        return Ok(Some(true));
    }
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM mcp_event_subscriptions WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?;
    Ok(exists.map(|_| false))
}

/// Revoke one subscription owned by the caller and suppress its pending deliveries.
///
/// Missing or already-revoked rows are an idempotent `false`, matching unsubscribe's
/// non-revealing contract.
pub(crate) fn revoke_subscription(
    conn: &Connection,
    principal_kind: EventPrincipalKind,
    principal_id: &str,
    id: &str,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let changed = conn.execute(
        "UPDATE mcp_event_subscriptions SET revoked_at_ms = ?1, updated_at_ms = ?1 \
         WHERE id = ?2 AND principal_kind = ?3 AND principal_id = ?4 AND revoked_at_ms IS NULL",
        params![now_ms, id, principal_kind.as_str(), principal_id],
    )?;
    Ok(changed > 0)
}
