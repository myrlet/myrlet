//! Round-local Progress snapshots and their ordering and receipt stamps.

use protocol::{ProgressSummary, TaskId};
use rusqlite::{params, Connection, OptionalExtension};

use crate::error::StoreError;

/// The stored Progress ordering stamps of one Round.
#[derive(Debug, Clone, Copy)]
pub struct ProgressStamps {
    pub observed_at_ms: i64,
}

/// The stored canonical Progress JSON of one Round, when any.
pub fn progress_json(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT progress_json FROM task_rounds WHERE task_id = ?1 AND number = ?2",
            params![task_id.as_str(), i64::from(number)],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

/// The Hub receipt time of the Round's latest accepted Progress report.
pub fn received_at_ms(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
) -> Result<Option<i64>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT progress_received_at_ms FROM task_rounds \
             WHERE task_id = ?1 AND number = ?2",
            params![task_id.as_str(), i64::from(number)],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

/// The immutable receipt time of the Round's first accepted Progress report.
pub fn first_accepted_at_ms(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
) -> Result<Option<i64>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT progress_first_accepted_at_ms FROM task_rounds \
             WHERE task_id = ?1 AND number = ?2",
            params![task_id.as_str(), i64::from(number)],
            |row| row.get(0),
        )
        .optional()?
        .flatten())
}

/// Read the stored Progress stamps for the stale-write check.
pub fn progress_stamps(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
) -> Result<Option<ProgressStamps>, StoreError> {
    let row: Option<(Option<i64>, Option<i64>, Option<i64>)> = conn
        .query_row(
            "SELECT progress_observed_at_ms, progress_first_accepted_at_ms, progress_received_at_ms \
             FROM task_rounds WHERE task_id = ?1 AND number = ?2",
            params![task_id.as_str(), i64::from(number)],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    Ok(row.and_then(|(observed, _, _)| {
        observed.map(|observed_at_ms| ProgressStamps { observed_at_ms })
    }))
}

/// Store the latest Round-local Progress snapshot under its ordering stamps.
pub fn write_progress(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
    document_json: &str,
    summary: ProgressSummary,
    observed_at_ms: i64,
    now_ms: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE task_rounds SET progress_json = ?1, progress_known_steps = ?2, \
         progress_completed_steps = ?3, progress_observed_at_ms = ?4, \
         progress_first_accepted_at_ms = COALESCE(progress_first_accepted_at_ms, ?5), \
         progress_received_at_ms = ?5 WHERE task_id = ?6 AND number = ?7",
        params![
            document_json,
            i64::from(summary.total_steps),
            i64::from(summary.resolved_steps),
            observed_at_ms,
            now_ms,
            task_id.as_str(),
            i64::from(number)
        ],
    )?;
    Ok(())
}
