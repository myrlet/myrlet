//! Single-Round lookups, bounded summary pages and batched Task-wide statistics.

use std::collections::HashMap;

use protocol::{RoundDetail, RoundPage, RoundStats, TaskId, Usage};
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use super::{round_row, RoundCommon, RoundRow, ROUND_DETAIL_COLUMNS, ROUND_SUMMARY_COLUMNS};
use crate::error::StoreError;
use crate::reads::PARAM_CHUNK;

/// The one open Round of `task_id`, if any.
pub fn open_round(conn: &Connection, task_id: &TaskId) -> Result<Option<RoundRow>, StoreError> {
    Ok(conn
        .query_row(
            &format!(
                "SELECT {ROUND_SUMMARY_COLUMNS}, {ROUND_DETAIL_COLUMNS} FROM task_rounds \
                 WHERE task_id = ?1 AND ended_at_ms IS NULL"
            ),
            params![task_id.as_str()],
            round_row,
        )
        .optional()?)
}

/// The highest observed Round number of `task_id`; `0` before the first Round.
pub fn latest_number(conn: &Connection, task_id: &TaskId) -> Result<u32, StoreError> {
    let max: Option<i64> = conn.query_row(
        "SELECT MAX(number) FROM task_rounds WHERE task_id = ?1",
        params![task_id.as_str()],
        |row| row.get(0),
    )?;
    match max {
        None => Ok(0),
        Some(number) => u32::try_from(number)
            .map_err(|_| StoreError::corrupt("stored Round number is out of range")),
    }
}

/// Whether the Round exists and is still open.
pub fn require_open_round(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
) -> Result<RoundRow, StoreError> {
    let round = load_round(conn, task_id, number)?;
    if round.ended_at_ms.is_some() {
        return Err(StoreError::InvalidTransition);
    }
    Ok(round)
}

pub fn load_round(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
) -> Result<RoundRow, StoreError> {
    conn.query_row(
        &numbered_round_sql(""),
        params![task_id.as_str(), i64::from(number)],
        round_row,
    )
    .optional()?
    .ok_or(StoreError::NotFound)
}

/// Report writers fetch the stamps they compare alongside the same validated Round.
pub(super) fn numbered_round_sql(extra_columns: &str) -> String {
    format!(
        "SELECT {ROUND_SUMMARY_COLUMNS}, {ROUND_DETAIL_COLUMNS}{extra_columns} FROM task_rounds \
         WHERE task_id = ?1 AND number = ?2"
    )
}

fn page_sql_with_since(since_filter: bool) -> String {
    if since_filter {
        format!(
            "SELECT {ROUND_SUMMARY_COLUMNS}, NULL AS progress_json, \
             NULL AS progress_observed_at_ms, NULL AS result_text \
             FROM task_rounds WHERE task_id = ?1 AND number > ?2 AND started_at_ms >= ?3 \
             ORDER BY number ASC LIMIT ?4"
        )
    } else {
        format!(
            "SELECT {ROUND_SUMMARY_COLUMNS}, NULL AS progress_json, \
             NULL AS progress_observed_at_ms, NULL AS result_text \
             FROM task_rounds WHERE task_id = ?1 AND number > ?2 \
             ORDER BY number ASC LIMIT ?3"
        )
    }
}

#[cfg(test)]
pub(crate) fn page_sql() -> String {
    page_sql_with_since(false)
}

/// One ascending Round page after `after`, bounded by `limit` (1..=100).
pub fn read_rounds(
    conn: &Connection,
    task_id: &TaskId,
    after: Option<u32>,
    limit: usize,
) -> Result<RoundPage, StoreError> {
    read_rounds_since(conn, task_id, after, limit, None)
}

/// One ascending Round page with an optional inclusive `startedAtMs` lower bound.
pub fn read_rounds_since(
    conn: &Connection,
    task_id: &TaskId,
    after: Option<u32>,
    limit: usize,
    since_ms: Option<i64>,
) -> Result<RoundPage, StoreError> {
    let limit = limit.clamp(1, protocol::MAX_ROUNDS_LIMIT);
    let after = after.unwrap_or(0);
    let fetch = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(&page_sql_with_since(since_ms.is_some()))?;
    let mut rows = match since_ms {
        Some(since_ms) => stmt.query_map(
            params![task_id.as_str(), i64::from(after), since_ms, fetch],
            round_row,
        )?,
        None => stmt.query_map(
            params![task_id.as_str(), i64::from(after), fetch],
            round_row,
        )?,
    };
    let mut rounds = Vec::new();
    let mut more = false;
    for row in rows.by_ref() {
        if rounds.len() == limit {
            more = true;
            break;
        }
        rounds.push(row?);
    }
    let summaries = rounds.iter().map(RoundRow::summary).collect();
    let next_after = more
        .then(|| rounds.last().map(|round| round.number))
        .flatten();
    Ok(RoundPage {
        rounds: summaries,
        next_after,
    })
}

/// One Round with its latest Progress and canonical result text.
pub fn read_round_detail(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
) -> Result<RoundDetail, StoreError> {
    let round = load_round(conn, task_id, number)?;
    Ok(RoundDetail {
        summary: round.summary(),
        progress: round.progress()?,
        result: round.result_text.filter(|text| !text.trim().is_empty()),
    })
}

const ROUND_STATS_COLUMNS: &str = "task_id, number, started_at_ms, ended_at_ms, \
     settled_received_at_ms, progress_known_steps, progress_completed_steps, has_usage, \
     usage_input_tokens, usage_output_tokens, usage_cache_read_tokens, \
     usage_cache_write_tokens, usage_reasoning_tokens";

fn round_stats_sql(placeholder_count: usize) -> String {
    format!(
        "SELECT {ROUND_STATS_COLUMNS} FROM task_rounds WHERE task_id IN ({}) \
         ORDER BY task_id ASC, number ASC",
        crate::reads::placeholders(placeholder_count)
    )
}

/// `EXPLAIN QUERY PLAN` for the batched Round stats query.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_round_stats(
    conn: &Connection,
    task_count: usize,
) -> Result<Vec<String>, StoreError> {
    let sql = round_stats_sql(task_count.max(1));
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {sql}"))
}

/// The derived [`RoundStats`] for each requested Task.
///
/// Reads only the persisted typed summary columns, never Progress JSON or Result text, so a
/// list projection stays bounded by the number of Rounds rather than their document size.
pub(crate) fn load_round_stats(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, RoundStats>, StoreError> {
    let mut map: HashMap<TaskId, RoundStats> = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = round_stats_sql(chunk.len());
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params_from_iter(chunk.iter().map(TaskId::as_str)),
            RoundCommon::read,
        )?;
        for row in rows {
            let row = row?;
            if let Some(stats) = map.get_mut(&row.task_id) {
                accumulate_round_stats(stats, &row);
            } else {
                let mut stats = RoundStats::default();
                accumulate_round_stats(&mut stats, &row);
                map.insert(row.task_id.clone(), stats);
            }
        }
    }
    Ok(map)
}

fn accumulate_round_stats(stats: &mut RoundStats, row: &RoundCommon) {
    stats.observed = stats.observed.saturating_add(1);
    stats.completed_steps = stats.completed_steps.saturating_add(row.completed_steps);
    stats.known_steps = stats.known_steps.saturating_add(row.known_steps);
    if let Some(ended) = row.ended_at_ms {
        stats.settled = stats.settled.saturating_add(1);
        stats.settled_received_at_ms = stats.settled_received_at_ms.max(row.settled_received_at_ms);
        stats.active_ms = stats
            .active_ms
            .saturating_add(u64::try_from(ended.saturating_sub(row.started_at_ms)).unwrap_or(0));
    } else {
        stats.current = Some(row.number);
    }
    if let Some(usage) = row.usage.as_ref() {
        stats
            .usage
            .get_or_insert_with(Usage::default)
            .accumulate(usage);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_pages_and_report_lookups_seek_the_task_local_primary_key() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        assert!(page_sql_with_since(true).contains("started_at_ms >= ?3"));
        for (sql, predicate) in [
            (page_sql(), "task_id=? AND number>?"),
            (page_sql_with_since(true), "task_id=? AND number>?"),
            (numbered_round_sql(""), "task_id=? AND number=?"),
        ] {
            let plan = crate::query_plan::explain(&conn, &format!("EXPLAIN QUERY PLAN {sql}"))
                .unwrap()
                .join("\n");
            assert!(
                plan.contains("SEARCH task_rounds USING INDEX") && plan.contains(predicate),
                "{plan}"
            );
            assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        }
    }
}
