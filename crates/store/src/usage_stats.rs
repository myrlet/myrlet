//! Read-only usage and latency aggregation for `GET /v1/stats/usage`.
//!
//! Every value is derived from the existing `tasks`, `task_claims`, and `task_rounds` rows.
//! No aggregate is stored, so the read can never drift from the authoritative facts. The
//! `--since` bound selects the Task cohort by `created_at_ms`; every Round, token, duration,
//! and per-Worker total is then computed over that same cohort.

use std::collections::BTreeMap;
use std::time::Duration;

use rusqlite::{params, Connection, Row, ToSql};

use protocol::{
    RoundDurationPercentiles, TaskStatus, TokenTotals, Usage, UsageRoundAggregate, UsageStatsQuery,
    UsageStatsResponse, UsageTaskCounts, WorkerId, WorkerUsage,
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

pub(crate) fn usage_stats_sql(filter: &str) -> String {
    format!(
        "SELECT r.usage_input_tokens, r.usage_output_tokens, r.usage_cache_read_tokens, \
         r.usage_cache_write_tokens, r.usage_reasoning_tokens, t.rowid, t.status, c.worker_id, \
         r.started_at_ms, r.ended_at_ms, r.tool_duration_ms, r.tool_call_count, r.tool_error_count \
         FROM tasks t LEFT JOIN task_claims c ON c.task_id = t.id \
         LEFT JOIN task_rounds r ON r.task_id = t.id WHERE {filter} \
         ORDER BY t.created_at_ms, t.id"
    )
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
    // One claim per Task. Keep its Rounds adjacent in creation-index order so that
    // even a claim with no Rounds contributes exactly once to the Worker count.
    let sql = usage_stats_sql(usage_stats_filter(query));
    let mut stmt = conn.prepare(&sql)?;
    let mut rows = stmt.query(values)?;
    let mut tasks = UsageTaskCounts::default();
    let mut rounds = 0;
    let mut durations = Vec::new();
    let mut tool = RoundToolAggregate::default();
    let mut usage = Usage::default();
    let mut per_worker: BTreeMap<WorkerId, (u64, Usage)> = BTreeMap::new();
    let mut last_task = None;
    let mut worker_usage = None;
    while let Some(row) = rows.next()? {
        let task = row.get::<_, i64>(5)?;
        if last_task != Some(task) {
            last_task = Some(task);
            count_task(&mut tasks, &row.get::<_, String>(6)?)?;
            worker_usage = match row.get::<_, Option<String>>(7)? {
                Some(raw) => {
                    let id = crate::error::stored_id("task_claims.worker_id", raw)?;
                    let (count, tokens) = per_worker.entry(id).or_default();
                    *count += 1;
                    Some(tokens)
                }
                None => None,
            };
        }
        let Some(start) = row.get::<_, Option<i64>>(8)? else {
            continue;
        };
        rounds += 1;
        let tokens = read_tokens(row)?;
        usage.accumulate(&tokens);
        if let Some(worker) = worker_usage.as_deref_mut() {
            worker.accumulate(&tokens);
        }
        if let Some(end) = row.get::<_, Option<i64>>(9)? {
            let duration = u64::try_from(end.saturating_sub(start)).unwrap_or(0);
            durations.push(duration);
            if let (Some(ms), Some(calls), Some(errors)) = (
                row.get::<_, Option<i64>>(10)?,
                row.get::<_, Option<i64>>(11)?,
                row.get::<_, Option<i64>>(12)?,
            ) {
                accumulate_counter(&mut tool.duration_ms, ms as u64);
                accumulate_counter(&mut tool.call_count, calls as u64);
                accumulate_counter(&mut tool.error_count, errors as u64);
                tool.reported_round_duration_ms =
                    tool.reported_round_duration_ms.saturating_add(duration);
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

#[derive(Default)]
struct RoundToolAggregate {
    duration_ms: Option<u64>,
    call_count: Option<u64>,
    error_count: Option<u64>,
    reported_round_duration_ms: u64,
}

impl RoundToolAggregate {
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

fn count_task(counts: &mut UsageTaskCounts, status: &str) -> Result<(), StoreError> {
    match TaskStatus::parse(status) {
        Some(TaskStatus::Finished) => counts.finished += 1,
        Some(TaskStatus::Failed) => counts.failed += 1,
        Some(TaskStatus::Cancelled) => counts.cancelled += 1,
        Some(_) => {}
        None => {
            return Err(StoreError::corrupt(format!(
                "unknown stored task status {status}"
            )))
        }
    }
    counts.total += 1;
    Ok(())
}

/// Both statistics queries project the five counters first. SQLite stores their
/// unsigned bit patterns as signed integers.
pub(crate) fn read_tokens(row: &Row<'_>) -> rusqlite::Result<Usage> {
    let counter = |index: usize| {
        row.get::<_, Option<i64>>(index)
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
