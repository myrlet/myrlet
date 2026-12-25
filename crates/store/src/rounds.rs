//! Durable Rounds: the storage of one contiguous work interval, its Round-local Progress
//! and canonical output, plus the derived read models (`task-model.md`, `round.rs`).
//!
//! A Round is a child of its Task, numbered Task-locally from 1, with at most one open
//! (`ended_at_ms IS NULL`) Round per Task enforced by a unique index. Round Summary fields are
//! persisted as typed derived columns on write; Task-wide totals still derive from the Rounds
//! on read.

use std::collections::HashMap;

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use protocol::{
    ProgressFileDocument, ProgressStep, ProgressSummary, RoundDetail, RoundEndReason, RoundPage,
    RoundStats, RoundSummary, TaskId, Usage,
};

use crate::error::{stored_id, StoreError};
use crate::reads::PARAM_CHUNK;

/// One stored Round's raw columns, before Progress decoding.
#[derive(Debug, Clone)]
pub struct RoundRow {
    pub task_id: TaskId,
    pub number: u32,
    pub started_at_ms: i64,
    pub ended_at_ms: Option<i64>,
    pub settled_received_at_ms: Option<i64>,
    pub reason: Option<RoundEndReason>,
    pub request_id: Option<String>,
    pub usage: Option<Usage>,
    pub tool_duration_ms: Option<u64>,
    pub tool_call_count: Option<u64>,
    pub tool_error_count: Option<u64>,
    pub completed_steps: u64,
    pub known_steps: u64,
    pub has_result: bool,
    pub progress_json: Option<String>,
    pub has_progress_stamps: bool,
    pub result_text: Option<String>,
}

impl RoundRow {
    /// The latest accepted Progress steps in index order, or `None` when unreported.
    pub fn progress(&self) -> Result<Option<Vec<ProgressStep>>, StoreError> {
        match &self.progress_json {
            None => Ok(None),
            Some(raw) => {
                let document: ProgressFileDocument =
                    serde_json::from_str(raw).map_err(|error| {
                        StoreError::corrupt(format!("stored Round progress is unreadable: {error}"))
                    })?;
                Ok(Some(document.progress))
            }
        }
    }

    /// The wire summary without Progress steps or result text.
    pub fn summary(&self) -> RoundSummary {
        RoundSummary {
            task_id: self.task_id.clone(),
            number: self.number,
            started_at_ms: self.started_at_ms,
            ended_at_ms: self.ended_at_ms,
            settled_received_at_ms: self.settled_received_at_ms,
            reason: self.reason,
            request_id: self.request_id.clone(),
            usage: self.usage,
            tool_duration_ms: self.tool_duration_ms,
            tool_call_count: self.tool_call_count,
            tool_error_count: self.tool_error_count,
            completed_steps: self.completed_steps,
            known_steps: self.known_steps,
            has_result: self.has_result,
        }
    }
}

const ROUND_SUMMARY_COLUMNS: &str = "task_id, number, started_at_ms, ended_at_ms, \
     settled_received_at_ms, reason, request_id, has_usage, usage_input_tokens, \
     usage_output_tokens, usage_cache_read_tokens, usage_cache_write_tokens, \
     usage_reasoning_tokens, tool_duration_ms, tool_call_count, tool_error_count, \
     progress_known_steps, progress_completed_steps, has_result";
const ROUND_DETAIL_COLUMNS: &str = "progress_json, progress_observed_at_ms, result_text";

fn unsigned_to_sql(value: u64) -> i64 {
    value as i64
}

fn sql_to_unsigned(value: i64) -> u64 {
    value as u64
}

fn nonnegative_column(row: &rusqlite::Row<'_>, name: &str) -> rusqlite::Result<u64> {
    let raw: i64 = row.get(name)?;
    u64::try_from(raw).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Integer,
            Box::new(StoredRoundError(format!(
                "stored Round column {name} is negative"
            ))),
        )
    })
}

fn read_usage_counter(row: &rusqlite::Row<'_>, name: &str) -> rusqlite::Result<Option<u64>> {
    let raw: Option<i64> = row.get(name)?;
    Ok(raw.map(sql_to_unsigned))
}

fn read_optional_nonnegative(row: &rusqlite::Row<'_>, name: &str) -> rusqlite::Result<Option<u64>> {
    let raw: Option<i64> = row.get(name)?;
    raw.map(|value| {
        u64::try_from(value).map_err(|_| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Integer,
                Box::new(StoredRoundError(format!(
                    "stored Round column {name} is negative"
                ))),
            )
        })
    })
    .transpose()
}

fn read_usage(row: &rusqlite::Row<'_>) -> rusqlite::Result<Option<Usage>> {
    let has_usage: bool = row.get("has_usage")?;
    if !has_usage {
        return Ok(None);
    }
    Ok(Some(Usage {
        input_tokens: read_usage_counter(row, "usage_input_tokens")?,
        output_tokens: read_usage_counter(row, "usage_output_tokens")?,
        cache_read_tokens: read_usage_counter(row, "usage_cache_read_tokens")?,
        cache_write_tokens: read_usage_counter(row, "usage_cache_write_tokens")?,
        reasoning_tokens: read_usage_counter(row, "usage_reasoning_tokens")?,
    }))
}

fn usage_sql_values(usage: Option<&Usage>) -> [Option<i64>; 5] {
    let Some(usage) = usage else {
        return [None; 5];
    };
    [
        usage.input_tokens.map(unsigned_to_sql),
        usage.output_tokens.map(unsigned_to_sql),
        usage.cache_read_tokens.map(unsigned_to_sql),
        usage.cache_write_tokens.map(unsigned_to_sql),
        usage.reasoning_tokens.map(unsigned_to_sql),
    ]
}

fn parse_reason(raw: Option<String>) -> rusqlite::Result<Option<RoundEndReason>> {
    raw.map(|value| {
        RoundEndReason::parse(&value).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                0,
                rusqlite::types::Type::Text,
                Box::new(StoredRoundError(format!(
                    "unknown stored Round reason {value}"
                ))),
            )
        })
    })
    .transpose()
}

#[derive(Debug)]
struct StoredRoundError(String);
impl std::fmt::Display for StoredRoundError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}
impl std::error::Error for StoredRoundError {}

fn round_number(row: &rusqlite::Row<'_>) -> rusqlite::Result<u32> {
    let number: i64 = row.get("number")?;
    u32::try_from(number).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Integer,
            Box::new(StoredRoundError(format!(
                "stored Round number {number} is out of range"
            ))),
        )
    })
}

/// The typed summary columns shared by the full Round row and the Task-wide aggregate
/// projection. Reading them here keeps both projections on one decode.
struct RoundCommon {
    task_id: TaskId,
    number: u32,
    started_at_ms: i64,
    ended_at_ms: Option<i64>,
    settled_received_at_ms: Option<i64>,
    completed_steps: u64,
    known_steps: u64,
    usage: Option<Usage>,
}

impl RoundCommon {
    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            task_id: stored_id("task_rounds.task_id", row.get::<_, String>("task_id")?)?,
            number: round_number(row)?,
            started_at_ms: row.get("started_at_ms")?,
            ended_at_ms: row.get("ended_at_ms")?,
            settled_received_at_ms: row.get("settled_received_at_ms")?,
            completed_steps: nonnegative_column(row, "progress_completed_steps")?,
            known_steps: nonnegative_column(row, "progress_known_steps")?,
            usage: read_usage(row)?,
        })
    }
}

fn round_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoundRow> {
    let common = RoundCommon::read(row)?;
    let result_text: Option<String> = row.get("result_text")?;
    let progress_observed_at_ms: Option<i64> = row.get("progress_observed_at_ms")?;
    Ok(RoundRow {
        task_id: common.task_id,
        number: common.number,
        started_at_ms: common.started_at_ms,
        ended_at_ms: common.ended_at_ms,
        settled_received_at_ms: common.settled_received_at_ms,
        reason: parse_reason(row.get("reason")?)?,
        request_id: row.get("request_id")?,
        usage: common.usage,
        tool_duration_ms: read_optional_nonnegative(row, "tool_duration_ms")?,
        tool_call_count: read_optional_nonnegative(row, "tool_call_count")?,
        tool_error_count: read_optional_nonnegative(row, "tool_error_count")?,
        completed_steps: common.completed_steps,
        known_steps: common.known_steps,
        has_result: row.get("has_result")?,
        progress_json: row.get("progress_json")?,
        has_progress_stamps: progress_observed_at_ms.is_some(),
        result_text,
    })
}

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
    Ok(max
        .and_then(|number| u32::try_from(number).ok())
        .unwrap_or(0))
}

/// Open the next Round. The caller has already enforced the serialized boundary; this
/// function enforces the durable numbering rule and the one-open-Round constraint.
pub fn insert_open_round(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
    request_id: Option<&str>,
    started_at_ms: i64,
) -> Result<(), StoreError> {
    if number == 0 || number != latest_number(conn, task_id)? + 1 {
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

/// Settle one open Round. Result text and Usage are stored by [`record_round_result`],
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

/// Store a Round-owned Result and/or Usage observation.
///
/// An older stamp is rejected when it would change stored data, and acknowledged as a
/// duplicate when it matches. Absent fields do not clear a stored value. Returns whether
/// the row changed.
pub fn record_round_result(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
    report: &protocol::RoundResultReport,
) -> Result<bool, StoreError> {
    if report
        .text
        .as_ref()
        .is_some_and(|text| text.len() > protocol::MAX_OUTPUT_TEXT_BYTES)
    {
        return Err(StoreError::invalid("round result exceeds the output bound"));
    }
    let tool_metrics = report.tool_metrics().map_err(StoreError::invalid)?;
    let row = load_round(conn, task_id, number)?;
    if let Some((duration, _, _)) = tool_metrics {
        let Some(ended_at_ms) = row.ended_at_ms else {
            return Err(StoreError::InvalidTransition);
        };
        let round_duration =
            u64::try_from(ended_at_ms.saturating_sub(row.started_at_ms)).unwrap_or(0);
        if duration > round_duration {
            return Err(StoreError::invalid(
                "tool duration exceeds the Round duration",
            ));
        }
    }
    let (result_stamp, usage_stamp, tool_stamp): (Option<i64>, Option<i64>, Option<i64>) = conn
        .query_row(
            "SELECT result_observed_at_ms, usage_observed_at_ms, tool_observed_at_ms \
             FROM task_rounds WHERE task_id = ?1 AND number = ?2",
            params![task_id.as_str(), i64::from(number)],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
    let result_text = report
        .text
        .as_deref()
        .filter(|text| !text.trim().is_empty());
    let apply_text = field_applies(
        report.observed_at_ms,
        report.text.is_some(),
        result_stamp,
        result_text == row.result_text.as_deref(),
    )?;
    let apply_usage = field_applies(
        report.observed_at_ms,
        report.usage.is_some(),
        usage_stamp,
        report.usage.as_ref() == row.usage.as_ref(),
    )?;
    let stored_tools = (
        row.tool_duration_ms,
        row.tool_call_count,
        row.tool_error_count,
    );
    let reported_tools = (
        report.tool_duration_ms,
        report.tool_call_count,
        report.tool_error_count,
    );
    let apply_tools = field_applies(
        report.observed_at_ms,
        tool_metrics.is_some(),
        tool_stamp,
        reported_tools == stored_tools,
    )?;
    if !apply_text && !apply_usage && !apply_tools {
        return Ok(false);
    }
    let [input_tokens, output_tokens, cache_read_tokens, cache_write_tokens, reasoning_tokens] =
        usage_sql_values(if apply_usage {
            report.usage.as_ref()
        } else {
            None
        });
    let tool_duration = report.tool_duration_ms.map(unsigned_to_sql);
    let tool_calls = report.tool_call_count.map(unsigned_to_sql);
    let tool_errors = report.tool_error_count.map(unsigned_to_sql);
    conn.execute(
        "UPDATE task_rounds SET \
         result_text = CASE WHEN ?1 THEN ?2 ELSE result_text END, \
         result_observed_at_ms = CASE WHEN ?1 THEN ?3 ELSE result_observed_at_ms END, \
         has_result = CASE WHEN ?1 THEN ?2 IS NOT NULL ELSE has_result END, \
         has_usage = CASE WHEN ?4 THEN 1 ELSE has_usage END, \
         usage_input_tokens = CASE WHEN ?4 THEN ?5 ELSE usage_input_tokens END, \
         usage_output_tokens = CASE WHEN ?4 THEN ?6 ELSE usage_output_tokens END, \
         usage_cache_read_tokens = CASE WHEN ?4 THEN ?7 ELSE usage_cache_read_tokens END, \
         usage_cache_write_tokens = CASE WHEN ?4 THEN ?8 ELSE usage_cache_write_tokens END, \
         usage_reasoning_tokens = CASE WHEN ?4 THEN ?9 ELSE usage_reasoning_tokens END, \
         usage_observed_at_ms = CASE WHEN ?4 THEN ?3 ELSE usage_observed_at_ms END, \
         tool_duration_ms = CASE WHEN ?10 THEN ?11 ELSE tool_duration_ms END, \
         tool_call_count = CASE WHEN ?10 THEN ?12 ELSE tool_call_count END, \
         tool_error_count = CASE WHEN ?10 THEN ?13 ELSE tool_error_count END, \
         tool_observed_at_ms = CASE WHEN ?10 THEN ?3 ELSE tool_observed_at_ms END \
         WHERE task_id = ?14 AND number = ?15",
        params![
            apply_text,
            result_text,
            report.observed_at_ms,
            apply_usage,
            input_tokens,
            output_tokens,
            cache_read_tokens,
            cache_write_tokens,
            reasoning_tokens,
            apply_tools,
            tool_duration,
            tool_calls,
            tool_errors,
            task_id.as_str(),
            i64::from(number)
        ],
    )?;
    Ok(true)
}

/// Whether a present field should be stored. An absent field is skipped. An older stamp that
/// would change the stored value is stale; an identical older or equal observation is a no-op.
fn field_applies(
    observed_at_ms: i64,
    present: bool,
    stored_stamp: Option<i64>,
    same_value: bool,
) -> Result<bool, StoreError> {
    if !present {
        return Ok(false);
    }
    match stored_stamp {
        Some(stamp) if observed_at_ms < stamp => {
            if same_value {
                Ok(false)
            } else {
                Err(StoreError::StaleWrite)
            }
        }
        Some(stamp) if observed_at_ms == stamp && same_value => Ok(false),
        _ => Ok(true),
    }
}

pub fn load_round(
    conn: &Connection,
    task_id: &TaskId,
    number: u32,
) -> Result<RoundRow, StoreError> {
    conn.query_row(
        &format!(
            "SELECT {ROUND_SUMMARY_COLUMNS}, {ROUND_DETAIL_COLUMNS} FROM task_rounds \
             WHERE task_id = ?1 AND number = ?2"
        ),
        params![task_id.as_str(), i64::from(number)],
        round_row,
    )
    .optional()?
    .ok_or(StoreError::NotFound)
}

/// One ascending Round page after `after`, bounded by `limit` (1..=100).
pub fn read_rounds(
    conn: &Connection,
    task_id: &TaskId,
    after: Option<u32>,
    limit: usize,
) -> Result<RoundPage, StoreError> {
    let limit = limit.clamp(1, protocol::MAX_ROUNDS_LIMIT);
    let after = after.unwrap_or(0);
    let fetch = i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(&format!(
        "SELECT {ROUND_SUMMARY_COLUMNS}, NULL AS progress_json, \
         NULL AS progress_observed_at_ms, NULL AS result_text \
         FROM task_rounds WHERE task_id = ?1 AND number > ?2 \
         ORDER BY number ASC LIMIT ?3"
    ))?;
    let rows = stmt.query_map(
        params![task_id.as_str(), i64::from(after), fetch],
        round_row,
    )?;
    let mut rounds = Vec::new();
    let mut more = false;
    for row in rows {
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

/// The canonical text of a complete final output Activity, if it is one.
///
/// A completed assistant message or the non-Harness actual-output kind qualifies; any other
/// item is not a Round Result and is never fabricated into one.
pub fn result_text(item: &protocol::ActivityItem) -> Option<&str> {
    match &item.data {
        protocol::ActivityData::Message(message)
            if message.role == protocol::MessageRole::Assistant
                && message.status == protocol::ActivityStatus::Completed =>
        {
            Some(&message.text)
        }
        protocol::ActivityData::Output(output) => Some(&output.text),
        _ => None,
    }
}

/// Store a Round Result for a Task this Worker claimed.
pub fn record_round_result_for_worker(
    conn: &mut Connection,
    worker_id: &protocol::WorkerId,
    task_id: &TaskId,
    number: u32,
    report: &protocol::RoundResultReport,
    now_ms: i64,
) -> Result<
    (
        protocol::RoundResultReceipt,
        Vec<protocol::HubEventEnvelope>,
    ),
    StoreError,
> {
    let tx = conn.transaction()?;
    crate::access::require_claimant(&tx, worker_id, task_id)?;
    let changed = record_round_result(&tx, task_id, number, report)?;
    let events = if changed {
        vec![crate::events::invalidation(
            crate::tasks::EVENT_TASK_LIFECYCLE,
            serde_json::json!({ "taskId": task_id.as_str(), "roundNumber": number }),
            now_ms,
        )]
    } else {
        Vec::new()
    };
    tx.commit()?;
    Ok((
        protocol::RoundResultReceipt {
            task_id: task_id.clone(),
            round_number: number,
            duplicate: !changed,
        },
        events,
    ))
}

const ROUND_STATS_COLUMNS: &str = "task_id, number, started_at_ms, ended_at_ms, \
     settled_received_at_ms, progress_known_steps, progress_completed_steps, has_usage, \
     usage_input_tokens, usage_output_tokens, usage_cache_read_tokens, \
     usage_cache_write_tokens, usage_reasoning_tokens";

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
        let sql = format!(
            "SELECT {ROUND_STATS_COLUMNS} FROM task_rounds WHERE task_id IN ({}) \
             ORDER BY task_id ASC, number ASC",
            crate::reads::placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params_from_iter(chunk.iter().map(TaskId::as_str)),
            RoundCommon::read,
        )?;
        for row in rows {
            let row = row?;
            accumulate_round_stats(map.entry(row.task_id.clone()).or_default(), &row);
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

    fn task_connection() -> (Connection, TaskId) {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let id = TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
                                status, created_at_ms, updated_at_ms) \
             VALUES (?1, ?1, 0, 'general', 't', '{}', 'running', 0, 0)",
            params![id.as_str()],
        )
        .unwrap();
        (conn, id)
    }

    fn summary(total_steps: u32, resolved_steps: u32) -> ProgressSummary {
        ProgressSummary {
            resolved_steps,
            total_steps,
            percentage: None,
        }
    }

    fn report(
        observed_at_ms: i64,
        text: Option<&str>,
        usage: Option<Usage>,
    ) -> protocol::RoundResultReport {
        protocol::RoundResultReport {
            observed_at_ms,
            text: text.map(str::to_owned),
            usage,
            tool_duration_ms: None,
            tool_call_count: None,
            tool_error_count: None,
        }
    }

    #[test]
    fn progress_write_derives_summary_fields_and_round_trips_detail() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        let progress = r#"{"progress":[
            {"index":1,"title":"a","status":"done","estimateMin":1},
            {"index":2,"title":"b","status":"running","estimateMin":2},
            {"index":3,"title":"c","status":"skipped","estimateMin":1}
        ]}"#;
        write_progress(&conn, &id, 1, progress, summary(3, 2), 110, 120).unwrap();

        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.summary.completed_steps, 2);
        assert_eq!(detail.summary.known_steps, 3);
        assert!(!detail.summary.has_result);
        assert!(detail.summary.usage.is_none());
        assert_eq!(detail.progress.as_ref().unwrap().len(), 3);
        let page = read_rounds(&conn, &id, None, 20).unwrap();
        assert_eq!(page.rounds, vec![detail.summary.clone()]);

        write_progress(&conn, &id, 1, r#"{"progress":[]}"#, summary(0, 0), 130, 140).unwrap();
        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.summary.completed_steps, 0);
        assert_eq!(detail.summary.known_steps, 0);
        assert_eq!(detail.progress.as_deref(), Some(&[][..]));
    }

    #[test]
    fn result_write_derives_has_result_and_typed_usage_columns() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        let usage = Usage {
            input_tokens: Some(u64::MAX),
            output_tokens: Some(i64::MAX as u64 + 1),
            cache_read_tokens: Some(0),
            cache_write_tokens: None,
            reasoning_tokens: Some(7),
        };
        record_round_result(&conn, &id, 1, &report(20, Some("final"), Some(usage))).unwrap();
        let row = load_round(&conn, &id, 1).unwrap();
        assert!(row.has_result);
        assert_eq!(row.result_text.as_deref(), Some("final"));
        assert_eq!(row.usage, Some(usage));

        // A whitespace-only result normalizes to NULL.
        record_round_result(&conn, &id, 1, &report(30, Some("   "), None)).unwrap();
        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert!(!detail.summary.has_result);
        assert!(detail.result.is_none());
        let row = load_round(&conn, &id, 1).unwrap();
        assert!(row.result_text.is_none() && !row.has_result);
        assert_eq!(
            detail.summary.usage,
            Some(usage),
            "absent Usage never clears"
        );

        // An all-null Usage report is still a reported Usage, not absence.
        record_round_result(&conn, &id, 1, &report(40, None, Some(Usage::default()))).unwrap();
        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.summary.usage, Some(Usage::default()));
        assert!(!detail.summary.has_result);
    }

    #[test]
    fn round_list_projection_skips_detail_columns() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        record_round_result(&conn, &id, 1, &report(150, Some("final"), None)).unwrap();
        conn.execute(
            "UPDATE task_rounds SET result_text = CAST(x'FF' AS TEXT), \
             progress_json = 'not-json' WHERE task_id = ?1",
            params![id.as_str()],
        )
        .unwrap();
        assert_eq!(read_rounds(&conn, &id, None, 20).unwrap().rounds.len(), 1);
        assert!(read_round_detail(&conn, &id, 1).is_err());
    }

    #[test]
    fn derived_statistics_aggregate_across_rounds_with_unsigned_usage() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        write_progress(&conn, &id, 1, r#"{"progress":[]}"#, summary(3, 2), 110, 120).unwrap();
        let usage = Usage {
            input_tokens: Some(u64::MAX),
            output_tokens: Some(i64::MAX as u64 + 1),
            cache_read_tokens: Some(0),
            cache_write_tokens: None,
            reasoning_tokens: Some(7),
        };
        record_round_result(&conn, &id, 1, &report(150, Some("settled"), Some(usage))).unwrap();
        close_round(&conn, &id, 1, RoundEndReason::Idle, 300, 305).unwrap();

        insert_open_round(&conn, &id, 2, None, 500).unwrap();
        write_progress(&conn, &id, 2, r#"{"progress":[]}"#, summary(1, 0), 510, 520).unwrap();
        record_round_result(&conn, &id, 2, &report(550, None, Some(usage))).unwrap();

        let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
        let from_rows = stats.get(&id).unwrap();
        assert_eq!(from_rows.observed, 2);
        assert_eq!(from_rows.settled, 1);
        assert_eq!(from_rows.current, Some(2));
        assert_eq!(from_rows.known_steps, 4);
        assert_eq!(from_rows.completed_steps, 2);
        assert_eq!(from_rows.active_ms, 200);
        assert_eq!(from_rows.settled_received_at_ms, Some(305));
        let total = from_rows.usage.unwrap();
        assert_eq!(total.input_tokens, Some(u64::MAX), "accumulation saturates");
        assert_eq!(
            total.output_tokens,
            Some(u64::MAX),
            "accumulation saturates"
        );
        assert_eq!(total.cache_read_tokens, Some(0));
        assert_eq!(total.cache_write_tokens, None);
        assert_eq!(total.reasoning_tokens, Some(14));
    }

    #[test]
    fn aggregate_projection_matches_the_round_summaries() {
        let (conn, id) = task_connection();
        let usage = Usage {
            input_tokens: Some(40),
            output_tokens: Some(7),
            ..Usage::default()
        };
        insert_open_round(&conn, &id, 1, Some("round_1"), 100).unwrap();
        write_progress(&conn, &id, 1, r#"{"progress":[]}"#, summary(4, 3), 110, 120).unwrap();
        record_round_result(&conn, &id, 1, &report(150, Some("first"), Some(usage))).unwrap();
        close_round(&conn, &id, 1, RoundEndReason::Idle, 260, 270).unwrap();

        insert_open_round(&conn, &id, 2, None, 300).unwrap();
        close_round(&conn, &id, 2, RoundEndReason::Closed, 700, 710).unwrap();

        insert_open_round(&conn, &id, 3, None, 800).unwrap();
        write_progress(&conn, &id, 3, r#"{"progress":[]}"#, summary(2, 1), 810, 820).unwrap();

        let rounds = read_rounds(&conn, &id, None, 20).unwrap().rounds;
        let mut expected = RoundStats::default();
        for round in &rounds {
            expected.observed = expected.observed.saturating_add(1);
            expected.completed_steps = expected
                .completed_steps
                .saturating_add(round.completed_steps);
            expected.known_steps = expected.known_steps.saturating_add(round.known_steps);
            if let Some(ended) = round.ended_at_ms {
                expected.settled = expected.settled.saturating_add(1);
                expected.settled_received_at_ms = expected
                    .settled_received_at_ms
                    .max(round.settled_received_at_ms);
                expected.active_ms = expected.active_ms.saturating_add(
                    u64::try_from(ended.saturating_sub(round.started_at_ms)).unwrap_or(0),
                );
            } else {
                expected.current = Some(round.number);
            }
            if let Some(usage) = round.usage.as_ref() {
                expected
                    .usage
                    .get_or_insert_with(Usage::default)
                    .accumulate(usage);
            }
        }
        let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
        assert_eq!(stats.get(&id), Some(&expected));
    }

    #[test]
    fn aggregate_projection_reads_only_typed_summary_columns() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        write_progress(&conn, &id, 1, r#"{"progress":[]}"#, summary(2, 1), 110, 120).unwrap();
        record_round_result(&conn, &id, 1, &report(150, Some("final"), None)).unwrap();
        conn.execute(
            "UPDATE task_rounds SET progress_json = 'not-json' WHERE task_id = ?1",
            params![id.as_str()],
        )
        .unwrap();
        let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
        assert_eq!(stats.get(&id).unwrap().known_steps, 2);
        assert_eq!(stats.get(&id).unwrap().completed_steps, 1);
        assert!(
            read_round_detail(&conn, &id, 1).is_err(),
            "the full projection still decodes the stored Progress document"
        );
    }

    #[test]
    fn an_all_null_usage_row_stays_reported() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        record_round_result(&conn, &id, 1, &report(20, None, Some(Usage::default()))).unwrap();
        let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
        assert_eq!(stats.get(&id).unwrap().usage, Some(Usage::default()));
    }

    #[test]
    fn an_older_result_is_not_blocked_by_a_newer_usage() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        let usage = protocol::Usage {
            input_tokens: Some(3),
            ..protocol::Usage::default()
        };
        record_round_result(&conn, &id, 1, &report(20, None, Some(usage))).unwrap();
        record_round_result(&conn, &id, 1, &report(10, Some("kept"), None)).unwrap();
        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.result.as_deref(), Some("kept"));
        assert_eq!(detail.summary.usage.unwrap().input_tokens, Some(3));
    }

    #[test]
    fn latest_settlement_receipt_aggregates_across_multiple_settled_rounds() {
        let (conn, id) = task_connection();
        for (number, receipt) in [(1_i64, 1_400_i64), (2, 2_400), (3, 1_900)] {
            let started = number * 1_000;
            insert_open_round(&conn, &id, number as u32, None, started).unwrap();
            close_round(
                &conn,
                &id,
                number as u32,
                RoundEndReason::Idle,
                started + 500,
                receipt,
            )
            .unwrap();
        }
        let stats = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
        let stats = stats.get(&id).expect("task statistics");
        assert_eq!(stats.settled, 3);
        assert_eq!(stats.settled_received_at_ms, Some(2_400));
        let rounds = read_rounds(&conn, &id, None, 20).unwrap().rounds;
        let receipts: Vec<Option<i64>> = rounds
            .iter()
            .map(|round| round.settled_received_at_ms)
            .collect();
        assert_eq!(
            receipts,
            vec![Some(1_400), Some(2_400), Some(1_900)],
            "the latest receipt is the maximum, not the last Round"
        );
    }

    #[test]
    fn tool_metrics_round_trip_while_absent_fields_leave_stored_values_unchanged() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        let mut open_metrics = report(20, None, None);
        open_metrics.tool_duration_ms = Some(400);
        open_metrics.tool_call_count = Some(3);
        open_metrics.tool_error_count = Some(1);
        assert!(matches!(
            record_round_result(&conn, &id, 1, &open_metrics),
            Err(StoreError::InvalidTransition)
        ));
        close_round(&conn, &id, 1, RoundEndReason::Idle, 600, 605).unwrap();
        record_round_result(&conn, &id, 1, &report(20, Some("final"), None)).unwrap();
        record_round_result(&conn, &id, 1, &open_metrics).unwrap();

        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.summary.tool_duration_ms, Some(400));
        assert_eq!(detail.summary.tool_call_count, Some(3));
        assert_eq!(detail.summary.tool_error_count, Some(1));

        // A later Result-only report leaves the stored tool metrics intact.
        record_round_result(&conn, &id, 1, &report(30, Some("updated"), None)).unwrap();
        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.result.as_deref(), Some("updated"));
        assert_eq!(detail.summary.tool_duration_ms, Some(400));
        assert_eq!(detail.summary.tool_call_count, Some(3));
        assert_eq!(detail.summary.tool_error_count, Some(1));

        // A later completion may correct a settled Round's metrics with a newer stamp.
        let mut corrected = report(35, None, None);
        corrected.tool_duration_ms = Some(350);
        corrected.tool_call_count = Some(4);
        corrected.tool_error_count = Some(1);
        record_round_result(&conn, &id, 1, &corrected).unwrap();
        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.summary.tool_duration_ms, Some(350));
        assert_eq!(detail.summary.tool_call_count, Some(4));
        assert_eq!(detail.summary.tool_error_count, Some(1));

        // A rejected partial triple or duration beyond the settled Round is InvalidInput.
        let mut partial = report(40, None, None);
        partial.tool_duration_ms = Some(1);
        assert!(matches!(
            record_round_result(&conn, &id, 1, &partial),
            Err(StoreError::InvalidInput(_))
        ));
        let mut too_long = report(40, None, None);
        too_long.tool_duration_ms = Some(501);
        too_long.tool_call_count = Some(1);
        too_long.tool_error_count = Some(0);
        assert!(matches!(
            record_round_result(&conn, &id, 1, &too_long),
            Err(StoreError::InvalidInput(_))
        ));
        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.summary.tool_duration_ms, Some(350));
    }

    #[test]
    fn corrupt_progress_json_is_still_rejected_by_the_detail_reader() {
        let (conn, id) = task_connection();
        insert_open_round(&conn, &id, 1, None, 100).unwrap();
        write_progress(&conn, &id, 1, "{not json", summary(0, 0), 110, 120).unwrap();
        assert!(read_round_detail(&conn, &id, 1).is_err());
    }
}
