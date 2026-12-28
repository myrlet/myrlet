//! Round boundaries. The lifecycle transaction also owns Task status and the report fence.

use protocol::{RoundEndReason, TaskId};
use rusqlite::{params, Connection};

use super::latest_number;
use crate::error::StoreError;

/// Open the next Round. The caller has already enforced the serialized boundary; this
/// function enforces the durable numbering rule and the one-open-Round constraint.
pub fn insert_open_round(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
    request_id: Option<&str>,
    started_at_ms: i64,
) -> Result<(), StoreError> {
    if number == 0 || latest_number(conn, task_id)?.checked_add(1) != Some(number) {
        return Err(StoreError::InvalidTransition);
    }
    conn.execute(
        "INSERT INTO task_rounds (task_id, number, started_at_ms, request_id) \
         VALUES (?1, ?2, ?3, ?4)",
        params![
            task_id.as_str(),
            i64::from(number),
            started_at_ms,
            request_id
        ],
    )?;
    Ok(())
}

/// Settle one open Round. Result text and Usage are stored by [`super::record_round_result`],
/// never by this transition.
pub fn close_round(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
    reason: RoundEndReason,
    ended_at_ms: i64,
    received_at_ms: i64,
) -> Result<(), StoreError> {
    let changed = conn.execute(
        "UPDATE task_rounds SET ended_at_ms = ?1, reason = ?2, settled_received_at_ms = ?3 \
         WHERE task_id = ?4 AND number = ?5 AND ended_at_ms IS NULL",
        params![
            ended_at_ms,
            reason.as_str(),
            received_at_ms,
            task_id.as_str(),
            i64::from(number)
        ],
    )?;
    if changed == 0 {
        return Err(StoreError::InvalidTransition);
    }
    Ok(())
}
