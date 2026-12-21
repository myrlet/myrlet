//! Delivery lease state, immutable bodies, retries, and subscription suppression.

use protocol::WebhookSigningKey;
use rusqlite::{params, Connection};

use crate::error::StoreError;
use crate::mcp_events_crypto::EventSecretKeyring;

use super::subscriptions::{decode_subscription, RawSubscription, StoredSubscription};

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

/// Lease due pending deliveries and return their immutable bodies for one attempt.
pub(crate) fn claim_due_deliveries(
    conn: &mut Connection,
    now_ms: i64,
    limit: usize,
    lease_ms: i64,
    max_attempts: i64,
    keyring: &EventSecretKeyring,
) -> Result<Vec<ClaimedDelivery>, StoreError> {
    let limit = limit.clamp(1, 64);
    let max_attempts = max_attempts.max(1);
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
        if raw.attempts >= max_attempts {
            tx.execute(
                "UPDATE mcp_event_deliveries SET status = 'failed', \
                 terminal_reason = 'retries_exhausted', lease_until_ms = NULL, updated_at_ms = ?1 \
                 WHERE subscription_id = ?2 AND event_id = ?3 AND status = 'pending'",
                params![now_ms, raw.subscription_id, raw.event_id],
            )?;
            continue;
        }
        let updated = tx.execute(
            "UPDATE mcp_event_deliveries SET lease_until_ms = ?1, attempts = attempts + 1, \
             updated_at_ms = ?2 \
             WHERE subscription_id = ?3 AND event_id = ?4 AND status = 'pending'",
            params![lease_until_ms, now_ms, raw.subscription_id, raw.event_id],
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
        DeliveryOutcome::Retry { next_attempt_at_ms } => conn.execute(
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
