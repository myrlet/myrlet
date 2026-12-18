//! Durable Rounds: the storage of one contiguous work interval, its Round-local Progress
//! and canonical output, plus the derived read models (`task-model.md`, `round.rs`).
//!
//! A Round is a child of its Task, numbered Task-locally from 1, with at most one open
//! (`ended_at_ms IS NULL`) Round per Task enforced by a unique index. No aggregate counter
//! is stored: step counts and usage totals derive from the stored snapshots on read.

use std::collections::HashMap;

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use protocol::{
    ProgressFileDocument, ProgressStep, RoundDetail, RoundEndReason, RoundPage, RoundStats,
    RoundSummary, TaskId, Usage,
};

use crate::error::StoreError;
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
    pub fn summary(&self) -> Result<RoundSummary, StoreError> {
        let (completed_steps, known_steps) = self.step_counts()?;
        Ok(RoundSummary {
            task_id: self.task_id.clone(),
            number: self.number,
            started_at_ms: self.started_at_ms,
            ended_at_ms: self.ended_at_ms,
            settled_received_at_ms: self.settled_received_at_ms,
            reason: self.reason,
            request_id: self.request_id.clone(),
            usage: self.usage,
            completed_steps,
            known_steps,
            has_result: self
                .result_text
                .as_ref()
                .is_some_and(|text| !text.trim().is_empty()),
        })
    }

    fn step_counts(&self) -> Result<(u64, u64), StoreError> {
        let Some(steps) = self.progress()? else {
            return Ok((0, 0));
        };
        let known = steps.len() as u64;
        let completed = steps
            .iter()
            .filter(|step| step.status.is_terminal())
            .count() as u64;
        Ok((completed, known))
    }
}

const ROUND_COLUMNS: &str = "task_id, number, started_at_ms, ended_at_ms, settled_received_at_ms, \
     reason, request_id, usage_json, progress_json, progress_observed_at_ms, result_text";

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

fn round_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoundRow> {
    let number: i64 = row.get("number")?;
    let number = u32::try_from(number).map_err(|_| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Integer,
            Box::new(StoredRoundError(format!(
                "stored Round number {number} is out of range"
            ))),
        )
    })?;
    let usage: Option<String> = row.get("usage_json")?;
    let usage = usage
        .map(|raw| {
            serde_json::from_str(&raw).map_err(|error| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(StoredRoundError(format!("stored Round usage: {error}"))),
                )
            })
        })
        .transpose()?;
    let result_text: Option<String> = row.get("result_text")?;
    let progress_observed_at_ms: Option<i64> = row.get("progress_observed_at_ms")?;
    Ok(RoundRow {
        task_id: TaskId::new(row.get::<_, String>("task_id")?),
        number,
        started_at_ms: row.get("started_at_ms")?,
        ended_at_ms: row.get("ended_at_ms")?,
        settled_received_at_ms: row.get("settled_received_at_ms")?,
        reason: parse_reason(row.get("reason")?)?,
        request_id: row.get("request_id")?,
        usage,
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
                "SELECT {ROUND_COLUMNS} FROM task_rounds WHERE task_id = ?1 AND ended_at_ms IS NULL"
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
    observed_at_ms: i64,
    now_ms: i64,
) -> Result<(), StoreError> {
    conn.execute(
        "UPDATE task_rounds SET progress_json = ?1, progress_observed_at_ms = ?2, \
         progress_first_accepted_at_ms = COALESCE(progress_first_accepted_at_ms, ?3), \
         progress_received_at_ms = ?3 WHERE task_id = ?4 AND number = ?5",
        params![
            document_json,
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
    let _ = load_round(conn, task_id, number)?;
    let (result_stamp, usage_stamp): (Option<i64>, Option<i64>) = conn.query_row(
        "SELECT result_observed_at_ms, usage_observed_at_ms FROM task_rounds          WHERE task_id = ?1 AND number = ?2",
        params![task_id.as_str(), i64::from(number)],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let row = load_round(conn, task_id, number)?;
    let apply_text = field_applies(
        report.observed_at_ms,
        report.text.is_some(),
        result_stamp,
        report.text.as_ref() == row.result_text.as_ref(),
    )?;
    let apply_usage = field_applies(
        report.observed_at_ms,
        report.usage.is_some(),
        usage_stamp,
        report.usage.as_ref() == row.usage.as_ref(),
    )?;
    if !apply_text && !apply_usage {
        return Ok(false);
    }
    let usage_json = match &report.usage {
        Some(usage) if apply_usage => Some(serde_json::to_string(usage)?),
        _ => None,
    };
    conn.execute(
        "UPDATE task_rounds SET          result_text = CASE WHEN ?1 THEN ?2 ELSE result_text END,          result_observed_at_ms = CASE WHEN ?1 THEN ?3 ELSE result_observed_at_ms END,          usage_json = CASE WHEN ?4 THEN ?5 ELSE usage_json END,          usage_observed_at_ms = CASE WHEN ?4 THEN ?3 ELSE usage_observed_at_ms END          WHERE task_id = ?6 AND number = ?7",
        params![
            apply_text,
            report.text.as_deref(),
            report.observed_at_ms,
            apply_usage,
            usage_json,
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
        &format!("SELECT {ROUND_COLUMNS} FROM task_rounds WHERE task_id = ?1 AND number = ?2"),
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
        "SELECT {ROUND_COLUMNS} FROM task_rounds WHERE task_id = ?1 AND number > ?2 \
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
    let mut summaries = Vec::with_capacity(rounds.len());
    for round in &rounds {
        summaries.push(round.summary()?);
    }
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
        summary: round.summary()?,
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

/// Derived Round aggregates per Task, fetched in one grouped statement per ID chunk.
pub(crate) fn load_round_rows(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, Vec<RoundRow>>, StoreError> {
    let mut map: HashMap<TaskId, Vec<RoundRow>> = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = format!(
            "SELECT {ROUND_COLUMNS} FROM task_rounds WHERE task_id IN ({}) \
             ORDER BY task_id ASC, number ASC",
            crate::reads::placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            params_from_iter(chunk.iter().map(TaskId::as_str)),
            round_row,
        )?;
        for row in rows {
            let round = row?;
            map.entry(round.task_id.clone()).or_default().push(round);
        }
    }
    Ok(map)
}

/// SQL that is `1` only for a stored Progress document the Rust deserializer is known to
/// accept with the same steps the grouped aggregate counts. Anything else is suspected and
/// re-derived from the full row, so a Summary can never disagree with a full Round read.
const PROGRESS_IS_READABLE: &str = "\
CASE \
  WHEN progress_json IS NULL THEN 1 \
  WHEN json_valid(progress_json) = 0 THEN 0 \
  WHEN json_type(progress_json) IS NOT 'object' THEN 0 \
  WHEN (SELECT COUNT(*) FROM json_each(progress_json)) <> \
       (SELECT COUNT(DISTINCT key) FROM json_each(progress_json)) THEN 0 \
  WHEN json_type(progress_json, '$.progress') IS NOT 'array' THEN 0 \
  WHEN EXISTS (SELECT 1 FROM json_each(progress_json, '$.progress') AS step WHERE \
       json_type(step.value) IS NOT 'object' \
       OR (SELECT COUNT(*) FROM json_each(step.value)) <> \
          (SELECT COUNT(DISTINCT key) FROM json_each(step.value)) \
       OR json_type(step.value, '$.index') IS NOT 'integer' \
       OR json_extract(step.value, '$.index') < 0 \
       OR json_extract(step.value, '$.index') > 4294967295 \
       OR json_type(step.value, '$.title') IS NOT 'text' \
       OR json_type(step.value, '$.status') IS NOT 'text' \
       OR json_extract(step.value, '$.status') NOT IN ('pending','running','blocked','done','skipped') \
       OR json_type(step.value, '$.estimateMin') IS NOT 'integer' \
       OR json_extract(step.value, '$.estimateMin') < 0 \
       OR json_extract(step.value, '$.estimateMin') > 4294967295 \
       OR (json_type(step.value, '$.detail') IS NOT NULL \
           AND json_type(step.value, '$.detail') NOT IN ('null','text')) \
       OR (json_type(step.value, '$.startedAtMs') IS NOT NULL \
           AND json_type(step.value, '$.startedAtMs') NOT IN ('null','integer')) \
       OR json_extract(step.value, '$.startedAtMs') < 0 \
       OR (json_type(step.value, '$.endedAtMs') IS NOT NULL \
           AND json_type(step.value, '$.endedAtMs') NOT IN ('null','integer')) \
       OR json_extract(step.value, '$.endedAtMs') < 0) THEN 0 \
  ELSE 1 \
END";

/// SQL that is `1` only for a stored Usage document the Rust deserializer is known to accept.
/// `Usage` denies unknown members and reads every counter as an unsigned integer, which is
/// stricter than SQLite's implicit text-to-number coercion. SQLite also reports a JSON integer
/// above `i64::MAX` as REAL from `json_extract` while `json_type` still says integer, so such
/// rows are suspect and re-derived from the Rust row decoder instead of the signed aggregate.
const USAGE_IS_READABLE: &str = "\
CASE \
  WHEN usage_json IS NULL THEN 1 \
  WHEN json_valid(usage_json) = 0 THEN 0 \
  WHEN json_type(usage_json) IS NOT 'object' THEN 0 \
  WHEN (SELECT COUNT(*) FROM json_each(usage_json)) <> \
       (SELECT COUNT(DISTINCT key) FROM json_each(usage_json)) THEN 0 \
  WHEN EXISTS (SELECT 1 FROM json_each(usage_json) AS field WHERE field.key NOT IN \
       ('inputTokens','outputTokens','cacheReadTokens','cacheWriteTokens','reasoningTokens')) THEN 0 \
  WHEN (json_type(usage_json, '$.inputTokens') IS NOT NULL \
        AND json_type(usage_json, '$.inputTokens') NOT IN ('null','integer')) \
    OR typeof(json_extract(usage_json, '$.inputTokens')) NOT IN ('null','integer') \
    OR json_extract(usage_json, '$.inputTokens') < 0 \
    OR (json_type(usage_json, '$.outputTokens') IS NOT NULL \
        AND json_type(usage_json, '$.outputTokens') NOT IN ('null','integer')) \
    OR typeof(json_extract(usage_json, '$.outputTokens')) NOT IN ('null','integer') \
    OR json_extract(usage_json, '$.outputTokens') < 0 \
    OR (json_type(usage_json, '$.cacheReadTokens') IS NOT NULL \
        AND json_type(usage_json, '$.cacheReadTokens') NOT IN ('null','integer')) \
    OR typeof(json_extract(usage_json, '$.cacheReadTokens')) NOT IN ('null','integer') \
    OR json_extract(usage_json, '$.cacheReadTokens') < 0 \
    OR (json_type(usage_json, '$.cacheWriteTokens') IS NOT NULL \
        AND json_type(usage_json, '$.cacheWriteTokens') NOT IN ('null','integer')) \
    OR typeof(json_extract(usage_json, '$.cacheWriteTokens')) NOT IN ('null','integer') \
    OR json_extract(usage_json, '$.cacheWriteTokens') < 0 \
    OR (json_type(usage_json, '$.reasoningTokens') IS NOT NULL \
        AND json_type(usage_json, '$.reasoningTokens') NOT IN ('null','integer')) \
    OR typeof(json_extract(usage_json, '$.reasoningTokens')) NOT IN ('null','integer') \
    OR json_extract(usage_json, '$.reasoningTokens') < 0 THEN 0 \
  ELSE 1 \
END";

/// SQLite integer `SUM` overflows above `i64::MAX`, while `SUM` over REALs is exact only
/// through `2^53`. Larger Usage totals are re-derived from the Rust rows instead.
const MAX_EXACT_SQL_USAGE_SUM: i64 = 1 << 53;

/// One Task's grouped aggregate row before Progress/Usage interpretation.
struct GroupedStats {
    task_id: TaskId,
    observed: i64,
    current: Option<i64>,
    settled: i64,
    settled_received_at_ms: Option<i64>,
    active_ms: i64,
    known_steps: i64,
    completed_steps: i64,
    usage_rows: i64,
    counters: [Option<i64>; 5],
    suspect_rows: i64,
}

/// The derived [`RoundStats`] for each requested Task, aggregated in SQL.
///
/// List and Snapshot projections need only the totals, not every Round's Progress document.
/// Computing them in one grouped statement keeps the read bounded by Task count instead of
/// transferring and re-parsing complete Round histories. A stored document the Rust
/// deserializer would reject, or whose Usage total exceeds SQLite's exact aggregate range,
/// is never folded into apparently valid SQL totals: that Task is re-derived from its full
/// rows, matching what a full Round read returns.
pub(crate) fn load_round_stats(
    conn: &Connection,
    ids: &[TaskId],
) -> Result<HashMap<TaskId, RoundStats>, StoreError> {
    let mut map = HashMap::new();
    for chunk in ids.chunks(PARAM_CHUNK) {
        let sql = format!(
            "SELECT task_id, \
                    COUNT(*) AS observed, \
                    MAX(CASE WHEN ended_at_ms IS NULL THEN number END) AS current, \
                    SUM(CASE WHEN ended_at_ms IS NOT NULL THEN 1 ELSE 0 END) AS settled, \
                    COALESCE(SUM(CASE WHEN ended_at_ms IS NOT NULL AND ended_at_ms > started_at_ms \
                                      THEN ended_at_ms - started_at_ms ELSE 0 END), 0) AS active_ms, \
                    COALESCE(SUM(CASE WHEN progress_json IS NULL THEN 0 \
                                      ELSE json_array_length(progress_json, '$.progress') END), 0) AS known_steps, \
                    COALESCE(SUM(CASE WHEN progress_json IS NULL THEN 0 \
                                      ELSE (SELECT COUNT(*) FROM json_each(progress_json, '$.progress') AS step \
                                            WHERE json_extract(step.value, '$.status') IN ('done','skipped')) END), 0) AS completed_steps, \
                    CAST(SUM(CASE WHEN typeof(json_extract(usage_json, '$.inputTokens')) = 'integer' \
                                 THEN CAST(json_extract(usage_json, '$.inputTokens') AS REAL) END) AS INTEGER) AS input_tokens, \
                    CAST(SUM(CASE WHEN typeof(json_extract(usage_json, '$.outputTokens')) = 'integer' \
                                 THEN CAST(json_extract(usage_json, '$.outputTokens') AS REAL) END) AS INTEGER) AS output_tokens, \
                    CAST(SUM(CASE WHEN typeof(json_extract(usage_json, '$.cacheReadTokens')) = 'integer' \
                                 THEN CAST(json_extract(usage_json, '$.cacheReadTokens') AS REAL) END) AS INTEGER) AS cache_read_tokens, \
                    CAST(SUM(CASE WHEN typeof(json_extract(usage_json, '$.cacheWriteTokens')) = 'integer' \
                                 THEN CAST(json_extract(usage_json, '$.cacheWriteTokens') AS REAL) END) AS INTEGER) AS cache_write_tokens, \
                    CAST(SUM(CASE WHEN typeof(json_extract(usage_json, '$.reasoningTokens')) = 'integer' \
                                 THEN CAST(json_extract(usage_json, '$.reasoningTokens') AS REAL) END) AS INTEGER) AS reasoning_tokens, \
                    SUM(CASE WHEN usage_json IS NULL THEN 0 ELSE 1 END) AS usage_rows, \
                    SUM(CASE WHEN ({PROGRESS_IS_READABLE}) = 0 OR ({USAGE_IS_READABLE}) = 0 \
                             THEN 1 ELSE 0 END) AS suspect_rows, \
                    MAX(CASE WHEN ended_at_ms IS NOT NULL THEN settled_received_at_ms END) \
                        AS settled_received_at_ms \
             FROM task_rounds WHERE task_id IN ({}) GROUP BY task_id",
            crate::reads::placeholders(chunk.len())
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(chunk.iter().map(TaskId::as_str)), |row| {
            let counters: [Option<i64>; 5] = [
                row.get(7)?,
                row.get(8)?,
                row.get(9)?,
                row.get(10)?,
                row.get(11)?,
            ];
            Ok(GroupedStats {
                task_id: TaskId::new(row.get::<_, String>(0)?),
                observed: row.get(1)?,
                current: row.get(2)?,
                settled: row.get(3)?,
                active_ms: row.get(4)?,
                known_steps: row.get(5)?,
                completed_steps: row.get(6)?,
                counters,
                usage_rows: row.get(12)?,
                suspect_rows: row.get(13)?,
                settled_received_at_ms: row.get(14)?,
            })
        })?;
        // A Task with any suspected document is re-derived from its rows instead of being
        // reported from an aggregate that the full read would have rejected.
        let mut suspects = Vec::new();
        for row in rows {
            let group = row?;
            let needs_usage_fallback = group
                .counters
                .iter()
                .flatten()
                .any(|&counter| counter >= MAX_EXACT_SQL_USAGE_SUM);
            if group.suspect_rows > 0 || needs_usage_fallback {
                suspects.push(group.task_id);
                continue;
            }
            let usage = if group.usage_rows == 0 {
                None
            } else {
                Some(Usage {
                    input_tokens: counter(group.counters[0])?,
                    output_tokens: counter(group.counters[1])?,
                    cache_read_tokens: counter(group.counters[2])?,
                    cache_write_tokens: counter(group.counters[3])?,
                    reasoning_tokens: counter(group.counters[4])?,
                })
            };
            map.insert(
                group.task_id,
                RoundStats {
                    current: group
                        .current
                        .map(|number| {
                            u32::try_from(number).map_err(|_| {
                                StoreError::corrupt("a stored Round number is out of range")
                            })
                        })
                        .transpose()?,
                    observed: u32::try_from(group.observed).unwrap_or(u32::MAX),
                    settled: u32::try_from(group.settled).unwrap_or(u32::MAX),
                    settled_received_at_ms: group.settled_received_at_ms,
                    completed_steps: u64::try_from(group.completed_steps)
                        .map_err(|_| StoreError::corrupt("a stored Round counter is negative"))?,
                    known_steps: u64::try_from(group.known_steps)
                        .map_err(|_| StoreError::corrupt("a stored Round counter is negative"))?,
                    active_ms: u64::try_from(group.active_ms)
                        .map_err(|_| StoreError::corrupt("a stored Round interval is negative"))?,
                    usage,
                },
            );
        }
        if !suspects.is_empty() {
            let rows = load_round_rows(conn, &suspects)?;
            for task_id in suspects {
                let stats = match rows.get(&task_id) {
                    Some(rounds) => round_stats(rounds)?,
                    None => RoundStats::default(),
                };
                map.insert(task_id, stats);
            }
        }
    }
    Ok(map)
}

/// A SQL usage counter as an unsigned value; a negative stored value is corruption, not
/// an unreported (`None`) field.
fn counter(value: Option<i64>) -> Result<Option<u64>, StoreError> {
    value
        .map(|amount| {
            u64::try_from(amount)
                .map_err(|_| StoreError::corrupt("a stored usage counter is negative"))
        })
        .transpose()
}

/// Fold stored Rounds into the derived [`RoundStats`] for one Task.
pub(crate) fn round_stats(rounds: &[RoundRow]) -> Result<RoundStats, StoreError> {
    let mut stats = RoundStats {
        current: None,
        observed: u32::try_from(rounds.len()).unwrap_or(u32::MAX),
        ..RoundStats::default()
    };
    for round in rounds {
        let (completed, known) = round.step_counts()?;
        stats.completed_steps = stats.completed_steps.saturating_add(completed);
        stats.known_steps = stats.known_steps.saturating_add(known);
        if let Some(ended) = round.ended_at_ms {
            stats.settled = stats.settled.saturating_add(1);
            stats.settled_received_at_ms = stats
                .settled_received_at_ms
                .max(round.settled_received_at_ms);
            stats.active_ms = stats.active_ms.saturating_add(
                u64::try_from(ended.saturating_sub(round.started_at_ms)).unwrap_or(0),
            );
        } else {
            stats.current = Some(round.number);
        }
        if let Some(usage) = &round.usage {
            stats
                .usage
                .get_or_insert_with(Usage::default)
                .accumulate(usage);
        }
    }
    Ok(stats)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task_connection(progress: &str, usage: Option<&str>) -> (Connection, TaskId) {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let id = TaskId::new("XK5JMRZTKWYP6Y63");
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
                                status, created_at_ms, updated_at_ms) \
             VALUES (?1, ?1, 0, 'general', 't', '{}', 'running', 0, 0)",
            params![id.as_str()],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason, \
                                      progress_json, usage_json) \
             VALUES (?1, 1, 100, 300, 'idle', ?2, ?3)",
            params![id.as_str(), progress, usage],
        )
        .unwrap();
        conn.execute(
            "INSERT INTO task_rounds (task_id, number, started_at_ms, progress_json) \
             VALUES (?1, 2, 500, ?2)",
            params![id.as_str(), progress],
        )
        .unwrap();
        (conn, id)
    }

    #[test]
    fn the_grouped_summary_matches_the_full_row_aggregate() {
        let progress = r#"{"progress":[
            {"index":1,"title":"a","status":"done","estimateMin":1},
            {"index":2,"title":"b","status":"running","estimateMin":2},
            {"index":3,"title":"c","status":"skipped","estimateMin":1}
        ]}"#;
        let usage = r#"{"inputTokens":10,"cacheReadTokens":3,"outputTokens":5}"#;
        let (conn, id) = task_connection(progress, Some(usage));
        let rows = load_round_rows(&conn, std::slice::from_ref(&id)).unwrap();
        let from_rows = round_stats(rows.get(&id).unwrap()).unwrap();
        let grouped = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
        assert_eq!(grouped.get(&id), Some(&from_rows));
        assert_eq!(from_rows.observed, 2);
        assert_eq!(from_rows.settled, 1);
        assert_eq!(from_rows.current, Some(2));
        assert_eq!(from_rows.known_steps, 6);
        assert_eq!(from_rows.completed_steps, 4);
        assert_eq!(from_rows.active_ms, 200);
        assert_eq!(
            from_rows.usage.and_then(|usage| usage.input_tokens),
            Some(10)
        );
    }

    #[test]
    fn an_unreadable_progress_document_is_an_error_not_empty_statistics() {
        let (conn, id) = task_connection("{not json", None);
        assert!(load_round_stats(&conn, std::slice::from_ref(&id)).is_err());
        let rows = load_round_rows(&conn, std::slice::from_ref(&id)).unwrap();
        assert!(round_stats(rows.get(&id).unwrap()).is_err());
    }

    /// Malformed persisted Progress must be rejected by both read paths. SQLite's JSON
    /// aggregate would otherwise count a step the Rust deserializer rejects, so the grouped
    /// read falls back to the full rows for that Task.
    #[test]
    fn progress_the_deserializer_rejects_is_never_folded_into_grouped_statistics() {
        for progress in [
            r#"{"progress":[{"index":1,"title":"a","status":"done"}]}"#,
            r#"{"progress":[{"index":"1","title":"a","status":"done","estimateMin":1}]}"#,
            r#"{"progress":[{"index":1,"title":"a","status":"finished","estimateMin":1}]}"#,
            r#"{"progress":{}}"#,
        ] {
            let (conn, id) = task_connection(progress, None);
            assert!(
                load_round_stats(&conn, std::slice::from_ref(&id)).is_err(),
                "grouped statistics accepted {progress}"
            );
            let rows = load_round_rows(&conn, std::slice::from_ref(&id)).unwrap();
            assert!(
                round_stats(rows.get(&id).unwrap()).is_err(),
                "the full rows accepted {progress}"
            );
        }
    }

    /// A stored Usage document the DTO rejects must be rejected by both read paths, even
    /// where SQLite would coerce the value (for example a numeric string) instead.
    #[test]
    fn usage_the_deserializer_rejects_is_never_folded_into_grouped_statistics() {
        for usage in [
            r#"{"inputTokens":"5"}"#,
            r#"{"inputTokens":1.5}"#,
            r#"{"inputTokens":-1}"#,
            r#"{"inputTokens":1,"unknown":2}"#,
        ] {
            let (conn, id) = task_connection(r#"{"progress":[]}"#, Some(usage));
            assert!(
                load_round_stats(&conn, std::slice::from_ref(&id)).is_err(),
                "grouped statistics accepted {usage}"
            );
            // Usage is decoded while the stored Round row loads, so the full read fails there.
            assert!(
                load_round_rows(&conn, std::slice::from_ref(&id)).is_err(),
                "the full rows accepted {usage}"
            );
        }
    }

    /// Valid `u64` Usage counters above `i64::MAX` become SQLite REAL through
    /// `json_extract`. The grouped Summary read must classify those rows as suspect and
    /// preserve the exact unsigned values from the Rust row decoder.
    #[test]
    fn usage_counters_above_i64_max_are_preserved_in_both_paths() {
        let cases = [
            (
                r#"{"inputTokens":9223372036854775808,"outputTokens":9223372036854775808,
                    "cacheReadTokens":9223372036854775808,"cacheWriteTokens":9223372036854775808,
                    "reasoningTokens":9223372036854775808}"#,
                i64::MAX as u64 + 1,
            ),
            (
                r#"{"inputTokens":18446744073709551615,"outputTokens":18446744073709551615,
                    "cacheReadTokens":18446744073709551615,"cacheWriteTokens":18446744073709551615,
                    "reasoningTokens":18446744073709551615}"#,
                u64::MAX,
            ),
        ];
        for (usage, expected) in cases {
            let (conn, id) = task_connection(r#"{"progress":[]}"#, Some(usage));
            let rows = load_round_rows(&conn, std::slice::from_ref(&id)).unwrap();
            let from_rows = round_stats(rows.get(&id).unwrap()).unwrap();
            let grouped = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
            assert_eq!(grouped.get(&id), Some(&from_rows));
            assert_eq!(
                from_rows.usage,
                Some(Usage {
                    input_tokens: Some(expected),
                    output_tokens: Some(expected),
                    cache_read_tokens: Some(expected),
                    cache_write_tokens: Some(expected),
                    reasoning_tokens: Some(expected),
                })
            );
        }
    }

    /// Two Rounds can each hold a valid counter below `i64::MAX` whose SQLite sum overflows
    /// the signed aggregate. The grouped read must fall back to Rust's saturating `u64`
    /// accumulation and match the full row read.
    #[test]
    fn cross_round_usage_sums_above_i64_max_match_full_rows() {
        let counter = i64::MAX - 1;
        let usage = format!(
            r#"{{"inputTokens":{counter},"outputTokens":{counter},
                "cacheReadTokens":{counter},"cacheWriteTokens":{counter},
                "reasoningTokens":{counter}}}"#
        );
        let (conn, id) = task_connection(r#"{"progress":[]}"#, Some(&usage));
        conn.execute(
            "UPDATE task_rounds SET usage_json = ?1 WHERE task_id = ?2 AND number = 2",
            params![usage, id.as_str()],
        )
        .unwrap();
        let rows = load_round_rows(&conn, std::slice::from_ref(&id)).unwrap();
        let from_rows = round_stats(rows.get(&id).unwrap()).unwrap();
        let grouped = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
        assert_eq!(grouped.get(&id), Some(&from_rows));
        let expected = (counter as u64) * 2;
        assert!(expected > i64::MAX as u64);
        assert_eq!(
            from_rows.usage,
            Some(Usage {
                input_tokens: Some(expected),
                output_tokens: Some(expected),
                cache_read_tokens: Some(expected),
                cache_write_tokens: Some(expected),
                reasoning_tokens: Some(expected),
            })
        );
    }

    /// A stored Usage document with every counter absent is still a reported Usage; both
    /// paths must fold it into `Some(default)` rather than an unreported `None`.
    #[test]
    fn an_all_null_usage_document_stays_reported_in_both_paths() {
        let usage = r#"{"inputTokens":null,"outputTokens":null,"cacheReadTokens":null,
                        "cacheWriteTokens":null,"reasoningTokens":null}"#;
        let (conn, id) = task_connection(r#"{"progress":[]}"#, Some(usage));
        let rows = load_round_rows(&conn, std::slice::from_ref(&id)).unwrap();
        let from_rows = round_stats(rows.get(&id).unwrap()).unwrap();
        let grouped = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
        assert_eq!(grouped.get(&id), Some(&from_rows));
        assert_eq!(from_rows.usage, Some(Usage::default()));
    }

    #[test]
    fn an_older_result_is_not_blocked_by_a_newer_usage() {
        let (conn, id) = task_connection(r#"{"progress":[]}"#, None);
        let usage = protocol::Usage {
            input_tokens: Some(3),
            ..protocol::Usage::default()
        };
        record_round_result(
            &conn,
            &id,
            1,
            &protocol::RoundResultReport {
                observed_at_ms: 20,
                text: None,
                usage: Some(usage),
            },
        )
        .unwrap();
        record_round_result(
            &conn,
            &id,
            1,
            &protocol::RoundResultReport {
                observed_at_ms: 10,
                text: Some("kept".into()),
                usage: None,
            },
        )
        .unwrap();
        let detail = read_round_detail(&conn, &id, 1).unwrap();
        assert_eq!(detail.result.as_deref(), Some("kept"));
        assert_eq!(detail.summary.usage.unwrap().input_tokens, Some(3));
    }

    fn multiple_settled_rounds(
        receipt_times: [i64; 3],
        usage: Option<&str>,
    ) -> (Connection, TaskId) {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let id = TaskId::new("0000000000000001");
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
                                status, created_at_ms, updated_at_ms) \
             VALUES (?1, ?1, 0, 'general', 't', '{}', 'running', 0, 0)",
            params![id.as_str()],
        )
        .unwrap();
        for (index, receipt) in receipt_times.into_iter().enumerate() {
            let number = (index + 1) as i64;
            let started = number * 1_000;
            conn.execute(
                "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason, \
                                          settled_received_at_ms, progress_json, usage_json) \
                 VALUES (?1, ?2, ?3, ?4, 'idle', ?5, '{\"progress\":[]}', ?6)",
                params![id.as_str(), number, started, started + 500, receipt, usage],
            )
            .unwrap();
        }
        (conn, id)
    }

    #[test]
    fn latest_settlement_receipt_aggregates_across_multiple_settled_rounds() {
        let high_usage = r#"{"inputTokens":9223372036854775808}"#;
        for (usage, path) in [
            (None, "grouped SQL"),
            (Some(high_usage), "full-row fallback"),
        ] {
            let (conn, id) = multiple_settled_rounds([1_400, 2_400, 1_900], usage);
            let rows = load_round_rows(&conn, std::slice::from_ref(&id)).unwrap();
            let from_rows = round_stats(rows.get(&id).unwrap()).unwrap();
            let grouped = load_round_stats(&conn, std::slice::from_ref(&id)).unwrap();
            assert_eq!(from_rows.settled, 3, "{path}");
            assert_eq!(from_rows.settled_received_at_ms, Some(2_400), "{path}");
            assert_eq!(grouped.get(&id), Some(&from_rows), "{path}");
            assert_eq!(
                grouped
                    .get(&id)
                    .and_then(|stats| stats.settled_received_at_ms),
                Some(2_400),
                "{path}"
            );
        }
    }
}
