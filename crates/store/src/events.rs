//! Append-only Hub event log: one row written inside every committed state transition.

use rusqlite::{params, Connection, Transaction};
use serde_json::Value;

use myrlet_protocol::HubEventEnvelope;

use crate::error::StoreError;

/// Every event kind the store can emit, each named through its owning constant.
///
/// The shared Web fixture and `crates/store/tests/event_kinds_test.rs` compare their
/// coverage against this list. Add a new emitted kind here and in the fixture in the same
/// change; the constants (not a second string literal) remain the canonical definition.
pub const EMITTED_EVENT_KINDS: &[&str] = &[
    crate::activity::EVENT_ACTIVITY,
    crate::activity::EVENT_DELIVERABLE,
    crate::tasks::EVENT_TASK_CREATED,
    crate::tasks::EVENT_TASK_QUEUED,
    crate::tasks::EVENT_TASK_UPDATED,
    crate::tasks::EVENT_TASK_DISPATCHED,
    crate::tasks::EVENT_TASK_FINISHED,
    crate::tasks::EVENT_TASK_CANCELLED,
    crate::tasks::EVENT_TASK_OWNER_CHANGED,
    crate::progress::EVENT_PROGRESS,
    crate::workers::EVENT_WORKER_PAIRED,
    crate::workers::EVENT_WORKER_ROTATED,
    crate::workers::EVENT_WORKER_REVOKED,
    crate::workers::EVENT_WORKER_APPROVED,
    crate::workers::EVENT_WORKER_UPDATED,
    crate::workers::EVENT_WORKER_INVENTORY_REPORTED,
    crate::metrics::EVENT_WORKER_METRICS_REPORTED,
    crate::space::EVENT_SPACE_CHANGED,
    crate::settings::EVENT_SECURITY_TRUST_UPDATED,
    crate::archive::EVENT_ARCHIVE,
    crate::reports::EVENT_CANCEL_REPORTED,
    crate::admin::EVENT_ADMIN_CREDENTIAL_REVOKED,
    crate::admin::EVENT_ADMIN_WEB_TOKEN_CHANGED,
    crate::capability::EVENT_CAPABILITY_CHANGED,
];

/// Append one event inside the caller's transaction and return its committed envelope.
pub fn insert_event(
    tx: &Transaction<'_>,
    kind: &str,
    payload: &Value,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    tx.execute(
        "INSERT INTO hub_events (kind, payload_json, created_at_ms) VALUES (?1, ?2, ?3)",
        params![kind, payload.to_string(), now_ms],
    )?;
    Ok(HubEventEnvelope {
        seq: u64::try_from(tx.last_insert_rowid())
            .map_err(|_| StoreError::corrupt("stored event sequence is negative"))?,
        kind: kind.to_string(),
        created_at_ms: now_ms,
        payload: payload.clone(),
    })
}

/// Newest committed event sequence, or `0` when the log is empty.
pub fn latest_seq(conn: &Connection) -> Result<u64, StoreError> {
    let seq: i64 = conn.query_row("SELECT COALESCE(MAX(seq), 0) FROM hub_events", [], |row| {
        row.get(0)
    })?;
    u64::try_from(seq).map_err(|_| StoreError::corrupt("stored event sequence is negative"))
}

/// Delete events outside the retained window and return how many rows were removed.
///
/// Retention keeps the newest `retention_window` events, exactly matching
/// [`list_events_after`]: a cursor at or after the oldest retained row still replays, and
/// an older one still fails closed with `CursorExpired`. The sequence column is an
/// `AUTOINCREMENT` key, so trimming never reuses a previously issued `seq`.
pub fn prune_events(conn: &Connection, retention_window: usize) -> Result<usize, StoreError> {
    let newest = latest_seq(conn)?;
    let oldest_retained = newest.saturating_sub(retention_window as u64);
    let removed = conn.execute(
        "DELETE FROM hub_events WHERE seq <= ?1",
        params![i64::try_from(oldest_retained).unwrap_or(i64::MAX)],
    )?;
    Ok(removed)
}

/// Backfill events after `after_seq`, rejecting cursors outside the retained log.
///
/// The newest `retention_window` events are retained; an older cursor cannot be replayed
/// and the caller must reload the Snapshot instead.
pub fn list_events_after(
    conn: &Connection,
    after_seq: u64,
    limit: usize,
    retention_window: usize,
) -> Result<Vec<HubEventEnvelope>, StoreError> {
    let latest = latest_seq(conn)?;
    if after_seq > latest {
        return Err(StoreError::invalid("cursor is ahead of the event log"));
    }
    if after_seq < latest.saturating_sub(retention_window as u64) {
        return Err(StoreError::CursorExpired);
    }
    let after = i64::try_from(after_seq).map_err(|_| StoreError::invalid("cursor too large"))?;
    let limit = i64::try_from(limit).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(
        "SELECT seq, kind, payload_json, created_at_ms FROM hub_events \
         WHERE seq > ?1 ORDER BY seq ASC LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![after, limit], |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut events = Vec::new();
    for row in rows {
        let (seq, kind, payload_json, created_at_ms) = row?;
        events.push(HubEventEnvelope {
            seq: u64::try_from(seq)
                .map_err(|_| StoreError::corrupt("stored event sequence is negative"))?,
            kind,
            created_at_ms,
            payload: serde_json::from_str(&payload_json)?,
        });
    }
    Ok(events)
}
