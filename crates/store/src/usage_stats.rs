//! Read-only usage and latency aggregation for `GET /v1/stats/usage`.
//!
//! Every value is derived from the existing `tasks`, `task_claims`, and `task_rounds` rows.
//! No aggregate is stored, so the read can never drift from the authoritative facts. The
//! `--since` bound selects the Task cohort by `created_at_ms`; every Round, token, duration,
//! and per-Worker total is then computed over that same cohort.

use std::collections::BTreeMap;

use rusqlite::types::Value;
use rusqlite::{params_from_iter, Connection};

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
    let filter = filter(query);
    let tasks = task_counts(conn, &filter)?;
    let (rounds, durations, usage, tool) = round_aggregates(conn, &filter)?;
    Ok(UsageStatsResponse {
        generated_at_ms: now_ms,
        since_ms: query.since_ms,
        space_id: query.space_id.clone(),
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
        workers: worker_breakdown(conn, &filter)?,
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

/// One mutable SQL filter over the aliased `tasks t` relation.
struct Filter {
    clause: String,
    values: Vec<Value>,
}

/// Execution Tasks (status not NULL; coordination groups are excluded) matching the cohort.
fn filter(query: &UsageStatsQuery) -> Filter {
    let mut clauses = vec!["t.status IS NOT NULL".to_string()];
    let mut values = Vec::new();
    if let Some(space_id) = &query.space_id {
        clauses.push("t.space_id = ?".to_string());
        values.push(Value::Text(space_id.as_str().to_string()));
    }
    if let Some(since_ms) = query.since_ms {
        clauses.push("t.created_at_ms >= ?".to_string());
        values.push(Value::Integer(since_ms));
    }
    Filter {
        clause: clauses.join(" AND "),
        values,
    }
}

fn task_counts(conn: &Connection, filter: &Filter) -> Result<UsageTaskCounts, StoreError> {
    let mut counts = UsageTaskCounts::default();
    let sql = format!(
        "SELECT status, COUNT(*) FROM tasks t WHERE {} GROUP BY status",
        filter.clause
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(filter.values.iter()), |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    for row in rows {
        let (status, count) = row?;
        let count = u64::try_from(count).unwrap_or(0);
        match TaskStatus::parse(&status) {
            Some(TaskStatus::Finished) => counts.finished = count,
            Some(TaskStatus::Failed) => counts.failed = count,
            Some(TaskStatus::Cancelled) => counts.cancelled = count,
            Some(_) => {}
            None => {
                return Err(StoreError::corrupt(format!(
                    "unknown stored task status {status}"
                )))
            }
        }
        counts.total = counts.total.saturating_add(count);
    }
    Ok(counts)
}

fn round_aggregates(
    conn: &Connection,
    filter: &Filter,
) -> Result<(u64, Vec<u64>, Usage, RoundToolAggregate), StoreError> {
    let sql = format!(
        "SELECT r.started_at_ms, r.ended_at_ms, r.usage_input_tokens, \
         r.usage_output_tokens, r.usage_cache_read_tokens, r.usage_cache_write_tokens, \
         r.usage_reasoning_tokens, r.tool_duration_ms, r.tool_call_count, r.tool_error_count \
         FROM task_rounds r JOIN tasks t ON t.id = r.task_id WHERE {}",
        filter.clause
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(filter.values.iter()), |row| {
        Ok((
            row.get::<_, i64>(0)?,
            row.get::<_, Option<i64>>(1)?,
            [
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<i64>>(6)?,
            ],
            [
                row.get::<_, Option<i64>>(7)?,
                row.get::<_, Option<i64>>(8)?,
                row.get::<_, Option<i64>>(9)?,
            ],
        ))
    })?;
    let mut total = 0_u64;
    let mut durations = Vec::new();
    let mut usage = Usage::default();
    let mut tools = RoundToolAggregate::default();
    for row in rows {
        let (started_at_ms, ended_at_ms, columns, tool_columns) = row?;
        total = total.saturating_add(1);
        if let Some(ended_at_ms) = ended_at_ms {
            let duration = u64::try_from(ended_at_ms.saturating_sub(started_at_ms)).unwrap_or(0);
            durations.push(duration);
            if let [Some(tool_duration), Some(tool_calls), Some(tool_errors)] = tool_columns {
                accumulate_counter(&mut tools.duration_ms, tool_duration as u64);
                accumulate_counter(&mut tools.call_count, tool_calls as u64);
                accumulate_counter(&mut tools.error_count, tool_errors as u64);
                tools.reported_round_duration_ms =
                    tools.reported_round_duration_ms.saturating_add(duration);
            }
        }
        accumulate_usage(&mut usage, columns);
    }
    Ok((total, durations, usage, tools))
}

/// Add one stored five-counter row to a running [`Usage`] total.
///
/// Counter columns keep the exact unsigned `u64` bit pattern in SQLite's signed INTEGER;
/// absent columns stay unknown rather than becoming zero.
pub(crate) fn accumulate_usage(usage: &mut Usage, columns: [Option<i64>; 5]) {
    let targets = [
        &mut usage.input_tokens,
        &mut usage.output_tokens,
        &mut usage.cache_read_tokens,
        &mut usage.cache_write_tokens,
        &mut usage.reasoning_tokens,
    ];
    for (target, raw) in targets.into_iter().zip(columns) {
        if let Some(raw) = raw {
            let amount = raw as u64;
            *target = Some(target.unwrap_or(0).saturating_add(amount));
        }
    }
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

fn worker_breakdown(conn: &Connection, filter: &Filter) -> Result<Vec<WorkerUsage>, StoreError> {
    let sql = format!(
        "SELECT c.worker_id, t.id, r.usage_input_tokens, r.usage_output_tokens, \
         r.usage_cache_read_tokens, r.usage_cache_write_tokens, r.usage_reasoning_tokens \
         FROM tasks t \
         JOIN task_claims c ON c.task_id = t.id \
         LEFT JOIN task_rounds r ON r.task_id = t.id \
         WHERE {} \
         ORDER BY c.worker_id, t.id, r.number",
        filter.clause
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(filter.values.iter()), |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            [
                row.get::<_, Option<i64>>(2)?,
                row.get::<_, Option<i64>>(3)?,
                row.get::<_, Option<i64>>(4)?,
                row.get::<_, Option<i64>>(5)?,
                row.get::<_, Option<i64>>(6)?,
            ],
        ))
    })?;
    let mut per_worker: BTreeMap<WorkerId, (u64, Usage)> = BTreeMap::new();
    let mut last_task: Option<(String, String)> = None;
    for row in rows {
        let (worker_raw, task_id, columns) = row?;
        let worker_id = crate::error::stored_id("task_claims.worker_id", worker_raw.clone())?;
        let entry = per_worker
            .entry(worker_id)
            .or_insert_with(|| (0, Usage::default()));
        let task_key = (worker_raw, task_id);
        if last_task.as_ref() != Some(&task_key) {
            entry.0 = entry.0.saturating_add(1);
            last_task = Some(task_key);
        }
        accumulate_usage(&mut entry.1, columns);
    }
    Ok(per_worker
        .into_iter()
        .map(|(worker_id, (tasks, usage))| WorkerUsage {
            worker_id,
            tasks,
            tokens: TokenTotals::from_usage(usage),
        })
        .collect())
}
