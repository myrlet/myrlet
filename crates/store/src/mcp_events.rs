//! Durable Remote MCP Events subscriptions and deliveries (`mcp-events.md`).
//!
//! Occurrence writers run inside the same SQLite transaction as the authoritative state
//! transition. One immutable external body is stored per `(subscription_id, event_id)`;
//! retries reuse those exact bytes and the Hub refreshes only the signing timestamp and
//! signature on each attempt.

use protocol::{
    EventFilter, EventName, EventOccurrence, EventPrincipalKind, EventScope, WebhookSigningKey,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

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

/// One claimed delivery attempt ready for the Hub dispatcher, with the sealed signing key
/// opened for this attempt. `signing_key` is `None` when decryption failed.
pub struct ClaimedDelivery {
    pub subscription_id: String,
    pub event_id: String,
    pub body: Vec<u8>,
    pub attempts: i64,
    pub subscription: StoredSubscription,
    pub signing_key: Option<WebhookSigningKey>,
}

/// Terminal or retry outcome recorded for one delivery.
#[derive(Debug, Clone)]
pub enum DeliveryOutcome {
    Delivered,
    Retry { next_attempt_at_ms: i64 },
    Failed { reason: String },
    Suppressed { reason: String },
}

/// Insert one pending delivery per matching active subscription, idempotently keyed by
/// `(subscription_id, event_id)`. Runs inside the authoritative state transaction.
pub(crate) fn emit_occurrence(
    tx: &Transaction<'_>,
    occurrence: &EventOccurrence,
) -> Result<usize, StoreError> {
    let event_name = occurrence.data.event_name();
    let body = occurrence
        .encode_webhook_body()
        .map_err(StoreError::internal)?;
    let subscribers = {
        let mut stmt = tx.prepare(
            "SELECT id, filter_json FROM mcp_event_subscriptions \
             WHERE event_name = ?1 AND revoked_at_ms IS NULL AND expires_at_ms > ?2",
        )?;
        let rows = stmt.query_map(
            params![event_name.as_str(), occurrence.occurred_at_ms],
            |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
        )?;
        let mut subscribers = Vec::new();
        for row in rows {
            subscribers.push(row?);
        }
        subscribers
    };
    let mut inserted = 0;
    for (subscription_id, filter_json) in subscribers {
        let filter: EventFilter = serde_json::from_str(&filter_json)
            .map_err(|_| StoreError::corrupt("stored MCP Events filter is not valid JSON"))?;
        if !occurrence.data.matches(&filter) {
            continue;
        }
        inserted += tx.execute(
            "INSERT OR IGNORE INTO mcp_event_deliveries \
             (subscription_id, event_id, body, status, attempts, next_attempt_at_ms, \
              created_at_ms, updated_at_ms) \
             VALUES (?1, ?2, ?3, 'pending', 0, ?4, ?4, ?4)",
            params![
                subscription_id,
                occurrence.event_id,
                body,
                occurrence.occurred_at_ms
            ],
        )?;
    }
    Ok(inserted)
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

type RawSubscription = (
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

fn read_subscription(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawSubscription> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
    ))
}

fn decode_subscription(raw: RawSubscription) -> Result<StoredSubscription, StoreError> {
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

/// Create, refresh, or reactivate one deterministic subscription and seal its signing key.
///
/// An active subscription with the same key only refreshes its expiry. A new key (or a
/// reactivation after unsubscribe) replaces the sealed key and bumps `secret_version`, so
/// the Hub re-runs the callback challenge.
pub(crate) fn upsert_subscription(
    conn: &mut Connection,
    input: &NewSubscription,
    keyring: &EventSecretKeyring,
    now_ms: i64,
) -> Result<StoredSubscription, StoreError> {
    let tx = conn.transaction()?;
    let existing: Option<(Option<i64>, i64, Vec<u8>, Vec<u8>)> = tx
        .query_row(
            "SELECT revoked_at_ms, secret_version, secret_nonce, secret_ciphertext \
             FROM mcp_event_subscriptions WHERE id = ?1",
            params![input.id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    match existing {
        Some((None, version, nonce, ciphertext)) => {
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
        Some((Some(_), version, _nonce, _ciphertext)) => {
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
) -> Result<bool, StoreError> {
    let stored: Option<(Option<i64>, Vec<u8>, Vec<u8>)> = conn
        .query_row(
            "SELECT revoked_at_ms, secret_nonce, secret_ciphertext \
             FROM mcp_event_subscriptions WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    let Some((revoked_at_ms, nonce, ciphertext)) = stored else {
        return Ok(false);
    };
    if revoked_at_ms.is_some() {
        return Ok(false);
    }
    let Ok(bytes) = keyring.open(&nonce, &ciphertext, id) else {
        return Ok(false);
    };
    Ok(WebhookSigningKey::from_bytes(bytes)
        .ok()
        .is_some_and(|stored| stored.matches(presented)))
}

/// Revoke one subscription owned by the caller and suppress its pending deliveries.
///
/// Missing or already-revoked rows are an idempotent `false`, matching unsubscribe's
/// non-revealing contract.
pub(crate) fn revoke_subscription(
    conn: &mut Connection,
    principal_kind: EventPrincipalKind,
    principal_id: &str,
    id: &str,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let tx = conn.transaction()?;
    let changed = tx.execute(
        "UPDATE mcp_event_subscriptions SET revoked_at_ms = ?1, updated_at_ms = ?1 \
         WHERE id = ?2 AND principal_kind = ?3 AND principal_id = ?4 AND revoked_at_ms IS NULL",
        params![now_ms, id, principal_kind.as_str(), principal_id],
    )?;
    if changed > 0 {
        tx.execute(
            "UPDATE mcp_event_deliveries SET status = 'suppressed', terminal_reason = 'unsubscribed', \
             lease_until_ms = NULL, updated_at_ms = ?1 \
             WHERE subscription_id = ?2 AND status = 'pending'",
            params![now_ms, id],
        )?;
    }
    tx.commit()?;
    Ok(changed > 0)
}

/// Whether every resource named by one subscription filter is currently readable by the
/// global Admin/OAuth coordination principal.
pub(crate) fn filter_targets_visible(
    conn: &Connection,
    filter: &EventFilter,
) -> Result<bool, StoreError> {
    if let Some(space_id) = &filter.space_id {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM spaces WHERE id = ?1)",
            params![space_id.as_str()],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
    }
    if let Some(task_id) = &filter.task_id {
        let task_space: Option<String> = conn
            .query_row(
                "SELECT space_id FROM tasks WHERE id = ?1",
                params![task_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        let Some(task_space) = task_space else {
            return Ok(false);
        };
        if filter
            .space_id
            .as_ref()
            .is_some_and(|space_id| space_id.as_str() != task_space)
        {
            return Ok(false);
        }
    }
    if let Some(worker_id) = &filter.worker_id {
        let exists: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM workers WHERE worker_id = ?1)",
            params![worker_id.as_str()],
            |row| row.get(0),
        )?;
        if !exists {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Delivery-time resource visibility recheck for one stored occurrence scope.
pub(crate) fn scope_visible(conn: &Connection, scope: &EventScope) -> Result<bool, StoreError> {
    if scope.space_id.is_none() && scope.task_id.is_none() && scope.worker_id.is_none() {
        return Ok(false);
    }
    filter_targets_visible(
        conn,
        &EventFilter {
            space_id: scope.space_id.clone(),
            task_id: scope.task_id.clone(),
            worker_id: scope.worker_id.clone(),
        },
    )
}

/// Lease due pending deliveries and return their immutable bodies for one attempt.
pub(crate) fn claim_due_deliveries(
    conn: &mut Connection,
    now_ms: i64,
    limit: usize,
    lease_ms: i64,
    keyring: &EventSecretKeyring,
) -> Result<Vec<ClaimedDelivery>, StoreError> {
    let limit = limit.clamp(1, 64);
    let tx = conn.transaction()?;
    let rows = {
        let mut stmt = tx.prepare(
            "SELECT d.subscription_id, d.event_id, d.body, d.attempts, \
                    s.id, s.principal_kind, s.principal_id, s.event_name, s.filter_json, \
                    s.callback_url, s.expires_at_ms, s.revoked_at_ms, s.secret_version, \
                    s.created_at_ms, s.updated_at_ms, s.secret_nonce, s.secret_ciphertext \
             FROM mcp_event_deliveries d JOIN mcp_event_subscriptions s ON s.id = d.subscription_id \
             WHERE d.status = 'pending' AND d.next_attempt_at_ms <= ?1 \
               AND (d.lease_until_ms IS NULL OR d.lease_until_ms <= ?1) \
             ORDER BY d.next_attempt_at_ms, d.subscription_id, d.event_id LIMIT ?2",
        )?;
        let mapped = stmt.query_map(params![now_ms, limit as i64], |row| {
            Ok(RawClaim {
                subscription_id: row.get(0)?,
                event_id: row.get(1)?,
                body: row.get(2)?,
                attempts: row.get(3)?,
                subscription: read_subscription_at(row, 4)?,
                nonce: row.get(15)?,
                ciphertext: row.get(16)?,
            })
        })?;
        let mut rows = Vec::new();
        for row in mapped {
            rows.push(row?);
        }
        rows
    };
    let lease_until_ms = now_ms.saturating_add(lease_ms);
    let mut claimed = Vec::with_capacity(rows.len());
    for raw in rows {
        let updated = tx.execute(
            "UPDATE mcp_event_deliveries SET lease_until_ms = ?1, attempts = attempts + 1, \
             updated_at_ms = ?2 \
             WHERE subscription_id = ?3 AND event_id = ?4 AND status = 'pending'",
            params![
                lease_until_ms,
                now_ms,
                raw.subscription_id,
                raw.event_id
            ],
        )?;
        if updated == 0 {
            continue;
        }
        let subscription = decode_subscription(raw.subscription)?;
        let signing_key = keyring
            .open(&raw.nonce, &raw.ciphertext, &subscription.id)
            .ok()
            .and_then(|bytes| WebhookSigningKey::from_bytes(bytes).ok());
        claimed.push(ClaimedDelivery {
            subscription_id: raw.subscription_id,
            event_id: raw.event_id,
            body: raw.body,
            attempts: raw.attempts + 1,
            subscription,
            signing_key,
        });
    }
    tx.commit()?;
    Ok(claimed)
}

struct RawClaim {
    subscription_id: String,
    event_id: String,
    body: Vec<u8>,
    attempts: i64,
    subscription: RawSubscription,
    nonce: Vec<u8>,
    ciphertext: Vec<u8>,
}

fn read_subscription_at(
    row: &rusqlite::Row<'_>,
    start: usize,
) -> rusqlite::Result<RawSubscription> {
    Ok((
        row.get(start)?,
        row.get(start + 1)?,
        row.get(start + 2)?,
        row.get(start + 3)?,
        row.get(start + 4)?,
        row.get(start + 5)?,
        row.get(start + 6)?,
        row.get(start + 7)?,
        row.get(start + 8)?,
        row.get(start + 9)?,
        row.get(start + 10)?,
    ))
}

/// Record one delivery outcome; returns `false` when the row was already terminal.
pub(crate) fn record_delivery_outcome(
    conn: &Connection,
    subscription_id: &str,
    event_id: &str,
    outcome: &DeliveryOutcome,
    now_ms: i64,
) -> Result<bool, StoreError> {
    let changed = match outcome {
        DeliveryOutcome::Delivered => conn.execute(
            "UPDATE mcp_event_deliveries SET status = 'delivered', lease_until_ms = NULL, \
             last_attempt_at_ms = ?1, updated_at_ms = ?1, terminal_reason = NULL \
             WHERE subscription_id = ?2 AND event_id = ?3 AND status = 'pending'",
            params![now_ms, subscription_id, event_id],
        )?,
        DeliveryOutcome::Retry {
            next_attempt_at_ms,
        } => conn.execute(
            "UPDATE mcp_event_deliveries SET status = 'pending', lease_until_ms = NULL, \
             last_attempt_at_ms = ?1, updated_at_ms = ?1, next_attempt_at_ms = ?2 \
             WHERE subscription_id = ?3 AND event_id = ?4 AND status = 'pending'",
            params![now_ms, next_attempt_at_ms, subscription_id, event_id],
        )?,
        DeliveryOutcome::Failed { reason } => conn.execute(
            "UPDATE mcp_event_deliveries SET status = 'failed', terminal_reason = ?1, \
             lease_until_ms = NULL, last_attempt_at_ms = ?2, updated_at_ms = ?2 \
             WHERE subscription_id = ?3 AND event_id = ?4 AND status = 'pending'",
            params![reason, now_ms, subscription_id, event_id],
        )?,
        DeliveryOutcome::Suppressed { reason } => conn.execute(
            "UPDATE mcp_event_deliveries SET status = 'suppressed', terminal_reason = ?1, \
             lease_until_ms = NULL, updated_at_ms = ?2 \
             WHERE subscription_id = ?3 AND event_id = ?4 AND status = 'pending'",
            params![reason, now_ms, subscription_id, event_id],
        )?,
    };
    Ok(changed > 0)
}

/// Suppress every still-pending delivery of one subscription (expiry, revoked principal, or
/// unsubscribe observed by the dispatcher).
pub(crate) fn suppress_pending_deliveries(
    conn: &Connection,
    subscription_id: &str,
    reason: &str,
    now_ms: i64,
) -> Result<usize, StoreError> {
    Ok(conn.execute(
        "UPDATE mcp_event_deliveries SET status = 'suppressed', terminal_reason = ?1, \
         lease_until_ms = NULL, updated_at_ms = ?2 \
         WHERE subscription_id = ?3 AND status = 'pending'",
        params![reason, now_ms, subscription_id],
    )?)
}
