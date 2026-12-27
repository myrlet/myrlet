//! Durable Rounds: the storage of one contiguous work interval, its Round-local Progress
//! and canonical output, plus the derived read models (`task-model.md`, `round.rs`).
//!
//! A Round is a child of its Task, numbered Task-locally from 1, with at most one open
//! (`ended_at_ms IS NULL`) Round per Task enforced by a unique index. Round Summary fields are
//! persisted as typed derived columns on write; Task-wide totals still derive from the Rounds
//! on read.

mod progress;
mod reads;
mod result;
#[cfg(test)]
mod tests;
mod transitions;

use protocol::{ProgressFileDocument, ProgressStep, RoundEndReason, RoundSummary, TaskId, Usage};

use crate::error::{stored_id, StoreError};

pub(crate) use progress::open_progress;
pub use progress::{
    first_accepted_at_ms, progress_json, progress_stamps, received_at_ms, write_progress,
    ProgressStamps,
};
pub(crate) use reads::load_round_stats;
pub use reads::{
    latest_number, load_round, open_round, read_round_detail, read_rounds, require_open_round,
};
pub use result::{record_round_result, record_round_result_for_worker, result_text};
pub use transitions::{close_round, insert_open_round};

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
