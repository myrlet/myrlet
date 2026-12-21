//! Durable Remote MCP Events subscriptions and deliveries (`mcp-events.md`).
//!
//! Occurrence writers run inside the same SQLite transaction as the authoritative state
//! transition. One immutable external body is stored per `(subscription_id, event_id)`;
//! retries reuse those exact bytes and the Hub refreshes only the signing timestamp and
//! signature on each attempt.

mod delivery;
mod subscriptions;

use protocol::{EventFilter, EventOccurrence, EventScope};
use rusqlite::{params, Connection, OptionalExtension, Transaction};

use crate::error::StoreError;

pub(crate) use delivery::{
    claim_due_deliveries, record_delivery_outcome, suppress_pending_deliveries,
};
pub use delivery::{ClaimedDelivery, DeliveryOutcome};
pub(crate) use subscriptions::{
    load_subscription, revoke_subscription, subscription_secret_matches, upsert_subscription,
};
pub use subscriptions::{NewSubscription, StoredSubscription};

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
