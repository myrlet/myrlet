//! Read-only usage and latency aggregation for `GET /v1/stats/usage`.
//!
//! Every value is derived from the existing `tasks`, `task_claims`, and `task_rounds` rows.
//! No aggregate is stored, so the read can never drift from the authoritative facts. The
//! `--since` bound selects the Task cohort by `created_at_ms`; every Round, token, duration,
//! and per-Worker total is then computed over that same cohort.

use std::collections::{BTreeMap, HashMap};
use std::time::Duration;

use rusqlite::functions::{Aggregate, Context, FunctionFlags};
use rusqlite::{params, Connection, Row, ToSql};

use protocol::{
    ExecutorKind, ModelUsage, RoundDurationPercentiles, TaskStatus, TokenTotals, Usage,
    UsageRoundAggregate, UsageStatsQuery, UsageStatsResponse, UsageTaskCounts, WorkerId,
    WorkerUsage,
};

use crate::error::StoreError;

/// Build the usage and latency aggregation for one filter as of `now_ms`.
pub fn usage_stats(
    conn: &Connection,
    query: &UsageStatsQuery,
    now_ms: i64,
) -> Result<UsageStatsResponse, StoreError> {
    let finish = scan_usage(conn, query, now_ms)?;
    Ok(finish())
}

impl crate::HubStore {
    /// Collect usage under the writer permit and finalize the response after release.
    pub async fn usage_stats_timed(
        &self,
        query: UsageStatsQuery,
        now_ms: i64,
        report: impl FnOnce(Duration, Duration),
    ) -> Result<UsageStatsResponse, StoreError> {
        let finish = self
            .db
            .call_timed(move |conn| scan_usage(conn, &query, now_ms), report)
            .await?;
        Ok(finish())
    }
}

pub(crate) fn usage_stats_filter(query: &UsageStatsQuery) -> &'static str {
    match (query.space_id.is_some(), query.since_ms.is_some()) {
        (false, false) => "1",
        (true, false) => "t.space_id = ?",
        (false, true) => "t.created_at_ms >= ?",
        (true, true) => "t.space_id = ? AND t.created_at_ms >= ?",
    }
}

const MODEL_COLUMNS: &str =
    "NULLIF(trim(json_extract(c.run_json, '$.model')), '') AS model, c.executor_kind";

pub(crate) fn usage_stats_task_sql(filter: &str) -> String {
    format!(
        "SELECT t.status, c.worker_id, COUNT(*), {MODEL_COLUMNS} \
         FROM tasks t LEFT JOIN task_claims c ON c.task_id = t.id \
         WHERE {filter} GROUP BY t.status, c.worker_id, model, c.executor_kind"
    )
}

pub(crate) fn usage_stats_round_sql(filter: &str) -> String {
    let reported_tool_round = "r.ended_at_ms IS NOT NULL \
        AND r.tool_duration_ms IS NOT NULL \
        AND r.tool_call_count IS NOT NULL \
        AND r.tool_error_count IS NOT NULL";
    format!(
        "SELECT c.worker_id, COUNT(*), \
         myrlet_u64_sum(r.usage_input_tokens), \
         myrlet_u64_sum(r.usage_output_tokens), \
         myrlet_u64_sum(r.usage_cache_read_tokens), \
         myrlet_u64_sum(r.usage_cache_write_tokens), \
         myrlet_u64_sum(r.usage_reasoning_tokens), \
         myrlet_u64_sum(CASE WHEN {reported_tool_round} THEN r.tool_duration_ms END), \
         myrlet_u64_sum(CASE WHEN {reported_tool_round} THEN r.tool_call_count END), \
         myrlet_u64_sum(CASE WHEN {reported_tool_round} THEN r.tool_error_count END), \
         myrlet_u64_sum(CASE WHEN {reported_tool_round} THEN \
             CASE WHEN r.ended_at_ms > r.started_at_ms \
                  THEN r.ended_at_ms - r.started_at_ms ELSE 0 END END), {MODEL_COLUMNS} \
         FROM tasks t JOIN task_rounds r ON r.task_id = t.id \
         LEFT JOIN task_claims c ON c.task_id = t.id \
         WHERE {filter} GROUP BY c.worker_id, model, c.executor_kind"
    )
}

pub(crate) fn usage_stats_duration_sql(filter: &str) -> String {
    format!(
        "SELECT r.started_at_ms, r.ended_at_ms, {MODEL_COLUMNS} \
         FROM tasks t JOIN task_rounds r ON r.task_id = t.id \
         LEFT JOIN task_claims c ON c.task_id = t.id \
         WHERE {filter} AND r.ended_at_ms IS NOT NULL"
    )
}

#[derive(Default)]
struct ModelTotals {
    tasks: u64,
    usage: Usage,
    durations: Vec<u64>,
}

fn model_key(row: &Row<'_>) -> Result<Option<(Option<String>, ExecutorKind)>, StoreError> {
    let Some(kind) = row.get::<_, Option<String>>("executor_kind")? else {
        return Ok(None);
    };
    let executor = ExecutorKind::parse(&kind)
        .ok_or_else(|| StoreError::corrupt(format!("unknown executor kind {kind}")))?;
    Ok(Some((row.get("model")?, executor)))
}

/// Return owned work so response construction can run after the connection is released.
fn scan_usage(
    conn: &Connection,
    query: &UsageStatsQuery,
    now_ms: i64,
) -> Result<impl FnOnce() -> UsageStatsResponse, StoreError> {
    let space = query.space_id.as_ref().map(|id| id.as_str());
    let values: &[&dyn ToSql] = match (space, query.since_ms) {
        (None, None) => params![],
        (Some(_), None) => params![space],
        (None, Some(_)) => params![query.since_ms],
        (Some(_), Some(_)) => params![space, query.since_ms],
    };
    let mut tasks = UsageTaskCounts::default();
    let mut per_worker: BTreeMap<WorkerId, (u64, Usage)> = BTreeMap::new();
    let mut per_model: HashMap<_, ModelTotals> = HashMap::new();
    let filter = usage_stats_filter(query);
    {
        let sql = usage_stats_task_sql(filter);
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(values)?;
        while let Some(row) = rows.next()? {
            let count = read_count(row, 2)?;
            accumulate_task(&mut tasks, &row.get::<_, String>(0)?, count)?;
            if let Some(key) = model_key(row)? {
                per_model.entry(key).or_default().tasks += count;
            }
            if let Some(raw) = row.get::<_, Option<String>>(1)? {
                let worker_id = crate::error::stored_id("task_claims.worker_id", raw)?;
                let entry = per_worker.entry(worker_id).or_default();
                entry.0 = entry.0.saturating_add(count);
            }
        }
    }
    let mut rounds = 0_u64;
    let mut tool = RoundToolAggregate::default();
    let mut usage = Usage::default();
    {
        let sql = usage_stats_round_sql(filter);
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(values)?;
        while let Some(row) = rows.next()? {
            rounds = rounds.saturating_add(read_count(row, 1)?);
            let group_usage = read_tokens_at(row, 2)?;
            usage.accumulate(&group_usage);
            if let Some(key) = model_key(row)? {
                per_model
                    .entry(key)
                    .or_default()
                    .usage
                    .accumulate(&group_usage);
            }
            tool.merge(RoundToolAggregate {
                duration_ms: read_u64(row, 7)?,
                call_count: read_u64(row, 8)?,
                error_count: read_u64(row, 9)?,
                reported_round_duration_ms: read_u64(row, 10)?.unwrap_or(0),
            });
            if let Some(raw) = row.get::<_, Option<String>>(0)? {
                let worker_id = crate::error::stored_id("task_claims.worker_id", raw)?;
                per_worker
                    .entry(worker_id)
                    .or_default()
                    .1
                    .accumulate(&group_usage);
            }
        }
    }
    let mut durations = Vec::new();
    {
        let sql = usage_stats_duration_sql(filter);
        let mut stmt = conn.prepare(&sql)?;
        let mut rows = stmt.query(values)?;
        while let Some(row) = rows.next()? {
            let start = row.get::<_, i64>(0)?;
            let end = row.get::<_, i64>(1)?;
            let duration = u64::try_from(end.saturating_sub(start)).unwrap_or(0);
            durations.push(duration);
            if let Some(key) = model_key(row)? {
                per_model.entry(key).or_default().durations.push(duration);
            }
        }
    }
    let since_ms = query.since_ms;
    let space_id = query.space_id.clone();
    Ok(move || UsageStatsResponse {
        generated_at_ms: now_ms,
        since_ms,
        space_id,
        tasks,
        rounds: UsageRoundAggregate {
            total: rounds,
            duration_ms: round_duration_percentiles(durations),
            tool_duration_ms: tool.duration_ms,
            tool_call_count: tool.call_count,
            tool_error_count: tool.error_count,
            tool_latency_share: tool.latency_share(),
            tool_error_rate: tool.error_rate(),
        },
        tokens: TokenTotals::from_usage(usage),
        models: {
            let mut models: Vec<_> = per_model
                .into_iter()
                .map(|((model, executor_kind), totals)| ModelUsage {
                    model,
                    executor_kind,
                    tasks: totals.tasks,
                    settled_rounds: totals.durations.len() as u64,
                    median_duration_ms: round_duration_percentiles(totals.durations).median,
                    tokens: TokenTotals::from_usage(totals.usage),
                })
                .collect();
            models.sort_unstable_by(|left, right| {
                (&left.model, left.executor_kind.as_str())
                    .cmp(&(&right.model, right.executor_kind.as_str()))
            });
            models
        },
        workers: per_worker
            .into_iter()
            .map(|(worker_id, (tasks, usage))| WorkerUsage {
                worker_id,
                tasks,
                tokens: TokenTotals::from_usage(usage),
            })
            .collect(),
    })
}

pub(crate) fn register_u64_sum(conn: &Connection) -> rusqlite::Result<()> {
    conn.create_aggregate_function(
        "myrlet_u64_sum",
        1,
        FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC,
        UnsignedSum,
    )
}

struct UnsignedSum;

impl Aggregate<Option<u64>, Option<i64>> for UnsignedSum {
    fn init(&self, _ctx: &mut Context<'_>) -> rusqlite::Result<Option<u64>> {
        Ok(None)
    }

    fn step(&self, ctx: &mut Context<'_>, acc: &mut Option<u64>) -> rusqlite::Result<()> {
        if let Some(raw) = ctx.get::<Option<i64>>(0)? {
            *acc = Some(acc.unwrap_or(0).saturating_add(raw as u64));
        }
        Ok(())
    }

    fn finalize(
        &self,
        _ctx: &mut Context<'_>,
        acc: Option<Option<u64>>,
    ) -> rusqlite::Result<Option<i64>> {
        Ok(acc.flatten().map(|total| total as i64))
    }
}

#[derive(Default)]
struct RoundToolAggregate {
    duration_ms: Option<u64>,
    call_count: Option<u64>,
    error_count: Option<u64>,
    reported_round_duration_ms: u64,
}

impl RoundToolAggregate {
    fn merge(&mut self, other: Self) {
        if let Some(value) = other.duration_ms {
            accumulate_counter(&mut self.duration_ms, value);
        }
        if let Some(value) = other.call_count {
            accumulate_counter(&mut self.call_count, value);
        }
        if let Some(value) = other.error_count {
            accumulate_counter(&mut self.error_count, value);
        }
        self.reported_round_duration_ms = self
            .reported_round_duration_ms
            .saturating_add(other.reported_round_duration_ms);
    }

    fn latency_share(&self) -> Option<f64> {
        let duration = self.duration_ms?;
        (self.reported_round_duration_ms > 0)
            .then(|| (duration as f64 / self.reported_round_duration_ms as f64).clamp(0.0, 1.0))
    }

    fn error_rate(&self) -> Option<f64> {
        let errors = self.error_count?;
        let calls = self.call_count?;
        (calls > 0).then_some(errors as f64 / calls as f64)
    }
}

fn accumulate_counter(target: &mut Option<u64>, value: u64) {
    *target = Some(target.unwrap_or(0).saturating_add(value));
}

fn accumulate_task(
    counts: &mut UsageTaskCounts,
    status: &str,
    count: u64,
) -> Result<(), StoreError> {
    match TaskStatus::parse(status) {
        Some(TaskStatus::Finished) => counts.finished = counts.finished.saturating_add(count),
        Some(TaskStatus::Failed) => counts.failed = counts.failed.saturating_add(count),
        Some(TaskStatus::Cancelled) => counts.cancelled = counts.cancelled.saturating_add(count),
        Some(_) => {}
        None => {
            return Err(StoreError::corrupt(format!(
                "unknown stored task status {status}"
            )))
        }
    }
    counts.total = counts.total.saturating_add(count);
    Ok(())
}

fn read_count(row: &Row<'_>, index: usize) -> rusqlite::Result<u64> {
    row.get::<_, i64>(index)
        .map(|count| u64::try_from(count).unwrap_or(0))
}

fn read_u64(row: &Row<'_>, index: usize) -> rusqlite::Result<Option<u64>> {
    row.get::<_, Option<i64>>(index)
        .map(|raw| raw.map(|value| value as u64))
}

/// SQLite stores unsigned counter bit patterns as signed integers. Decode the five
/// counters beginning at `offset` back to their wire values.
pub(crate) fn read_tokens_at(row: &Row<'_>, offset: usize) -> rusqlite::Result<Usage> {
    let counter = |index: usize| {
        row.get::<_, Option<i64>>(offset + index)
            .map(|raw| raw.map(|n| n as u64))
    };
    Ok(Usage {
        input_tokens: counter(0)?,
        output_tokens: counter(1)?,
        cache_read_tokens: counter(2)?,
        cache_write_tokens: counter(3)?,
        reasoning_tokens: counter(4)?,
    })
}

pub(crate) fn read_tokens(row: &Row<'_>) -> rusqlite::Result<Usage> {
    read_tokens_at(row, 0)
}

/// Nearest-rank percentiles over settled Round durations.
fn round_duration_percentiles(mut durations: Vec<u64>) -> RoundDurationPercentiles {
    if durations.is_empty() {
        return RoundDurationPercentiles::default();
    }
    durations.sort_unstable();
    RoundDurationPercentiles {
        median: Some(nearest_rank(&durations, 50)),
        p90: Some(nearest_rank(&durations, 90)),
        max: durations.last().copied(),
    }
}

fn nearest_rank(sorted: &[u64], percent: u128) -> u64 {
    let count = sorted.len() as u128;
    let rank = (percent * count).div_ceil(100).clamp(1, count) as usize;
    sorted[rank - 1]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_handles_unsorted_extremes_and_even_counts() {
        let stats = round_duration_percentiles(vec![u64::MAX, 9, 7, 8, 6, 5, 4, 3, 2, 0]);
        assert_eq!(stats.median, Some(5));
        assert_eq!(stats.p90, Some(9));
        assert_eq!(stats.max, Some(u64::MAX));
    }
}
