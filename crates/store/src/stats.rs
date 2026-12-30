//! Read-only Hub operations statistics for `GET /v1/stats`.
//!
//! Every field is computed from the existing `tasks` and `workers` rows plus the in-memory
//! live-connection map. No counter is stored, so the overview can never drift from the
//! authoritative store, and it reserves no capacity.

use std::collections::HashSet;

use rusqlite::Connection;

use protocol::{
    QueuedStats, StatsResponse, StatsTotals, TaskStatus, TaskStatusCounts, Usage, WorkerId,
    WorkerStats,
};

use crate::error::StoreError;

/// Read-only counters for the Prometheus `/metrics` exposition.
///
/// Like [`stats`], every value is computed from existing rows and holds no counter state.
pub struct PrometheusCounts {
    pub tasks: TaskStatusCounts,
    pub rounds: u64,
    pub tokens: Usage,
}

/// The Prometheus Round aggregate projects only usage counters, matching the covering
/// `idx_task_rounds_usage` index instead of reading wide Round rows.
const PROMETHEUS_ROUNDS_SQL: &str =
    "SELECT usage_input_tokens, usage_output_tokens, usage_cache_read_tokens, \
     usage_cache_write_tokens, usage_reasoning_tokens FROM task_rounds";

/// `EXPLAIN QUERY PLAN` for the Prometheus Round aggregate.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_prometheus_rounds(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {PROMETHEUS_ROUNDS_SQL}"))
}

/// Aggregate Task statuses, Round count, and reported tokens for `/metrics`.
pub fn prometheus_counts(conn: &Connection) -> Result<PrometheusCounts, StoreError> {
    let tasks = task_status_counts(conn)?;
    let mut rounds = 0;
    let mut tokens = Usage::default();
    let mut stmt = conn.prepare(PROMETHEUS_ROUNDS_SQL)?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        rounds += 1;
        tokens.accumulate(&crate::usage_stats::read_tokens(row)?);
    }
    Ok(PrometheusCounts {
        tasks,
        rounds,
        tokens,
    })
}

/// Build the operations overview as of `now_ms`.
pub fn stats(
    conn: &Connection,
    online_map: &HashSet<WorkerId>,
    now_ms: i64,
) -> Result<StatsResponse, StoreError> {
    let tasks = task_status_counts(conn)?;
    let workers = worker_stats(conn, online_map)?;
    let queued = queued_stats(conn, now_ms, tasks.queued)?;
    Ok(StatsResponse {
        generated_at_ms: now_ms,
        workers,
        totals: StatsTotals {
            tasks: tasks.draft
                + tasks.held
                + tasks.queued
                + tasks.starting
                + tasks.running
                + tasks.idle
                + tasks.closing
                + tasks.finished
                + tasks.failed
                + tasks.cancelled,
        },
        tasks,
        queued,
    })
}

fn task_status_counts(conn: &Connection) -> Result<TaskStatusCounts, StoreError> {
    let mut counts = TaskStatusCounts::default();
    let mut stmt = conn.prepare("SELECT status, COUNT(*) FROM tasks GROUP BY status")?;
    let rows = stmt.query_map([], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
    })?;
    for row in rows {
        let (status, count) = row?;
        let count = u64::try_from(count).unwrap_or(0);
        match TaskStatus::parse(&status) {
            Some(TaskStatus::Draft) => counts.draft = count,
            Some(TaskStatus::Held) => counts.held = count,
            Some(TaskStatus::Queued) => counts.queued = count,
            Some(TaskStatus::Starting) => counts.starting = count,
            Some(TaskStatus::Running) => counts.running = count,
            Some(TaskStatus::Idle) => counts.idle = count,
            Some(TaskStatus::Closing) => counts.closing = count,
            Some(TaskStatus::Finished) => counts.finished = count,
            Some(TaskStatus::Failed) => counts.failed = count,
            Some(TaskStatus::Cancelled) => counts.cancelled = count,
            None => {
                return Err(StoreError::corrupt(format!(
                    "unknown stored task status {status}"
                )))
            }
        }
    }
    Ok(counts)
}

fn worker_stats(
    conn: &Connection,
    online_map: &HashSet<WorkerId>,
) -> Result<WorkerStats, StoreError> {
    let (enrolled, pending): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COUNT(*) FILTER (WHERE approval = 'pending' AND revoked = 0) FROM workers",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let online = u64::try_from(online_map.len()).unwrap_or(u64::MAX);
    Ok(WorkerStats {
        online,
        offline: (enrolled as u64).saturating_sub(online),
        pending_approval: pending as u64,
    })
}

fn queued_stats(conn: &Connection, now_ms: i64, count: u64) -> Result<QueuedStats, StoreError> {
    // A queued Task is dependency-ready when every declared dependency's condition is
    // satisfied: `finished` requires the prerequisite to be finished, and `idle` accepts
    // a finished prerequisite or a durable Round settled with reason `idle`. This is only
    // the dependency condition: Worker connectivity, approval, Slots, and capability fit
    // are scheduling concerns and are intentionally not evaluated here.
    let (oldest_created, dependency_ready): (Option<i64>, i64) = conn.query_row(
        "SELECT MIN(t.created_at_ms), COUNT(*) FILTER (WHERE NOT EXISTS ( \
             SELECT 1 FROM task_dependencies d JOIN tasks dep ON dep.id = d.depends_on_task_id \
             WHERE d.task_id = t.id AND NOT ( \
                 dep.status = 'finished' OR ( \
                     d.condition = 'idle' AND EXISTS ( \
                         SELECT 1 FROM task_rounds r \
                         WHERE r.task_id = dep.id AND r.reason = 'idle' \
                           AND r.ended_at_ms IS NOT NULL \
                     ) \
                 ) \
             ) \
         )) FROM tasks t WHERE t.status = 'queued'",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(QueuedStats {
        count,
        oldest_queued_for_ms: oldest_created
            .map(|created| u64::try_from(now_ms.saturating_sub(created).max(0)).unwrap_or(0)),
        dependency_ready: dependency_ready as u64,
    })
}

#[cfg(test)]
mod tests {
    use rusqlite::Connection;

    use super::prometheus_counts;

    #[test]
    fn prometheus_counts_accumulate_rounds_and_preserve_unsigned_token_totals() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        conn.execute_batch(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
                 status, created_at_ms, updated_at_ms) \
             VALUES ('0000000000000001', '0000000000000001', 1, 'general', 't', '{}', \
                 'running', 1, 1); \
             INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, has_usage, \
                 usage_input_tokens, usage_output_tokens, usage_cache_read_tokens, \
                 usage_cache_write_tokens, usage_reasoning_tokens) VALUES \
                 ('0000000000000001', 1, 1, 2, 1, 100, 20, 300, 5, NULL), \
                 ('0000000000000001', 2, 3, 4, 1, 0, 0, NULL, NULL, 7), \
                 ('0000000000000001', 3, 5, 6, 0, NULL, NULL, NULL, NULL, NULL);",
        )
        .unwrap();

        let counts = prometheus_counts(&conn).unwrap();
        assert_eq!(counts.rounds, 3);
        assert_eq!(counts.tokens.input_tokens, Some(100));
        assert_eq!(counts.tokens.output_tokens, Some(20));
        assert_eq!(counts.tokens.cache_read_tokens, Some(300));
        assert_eq!(counts.tokens.cache_write_tokens, Some(5));
        assert_eq!(counts.tokens.reasoning_tokens, Some(7));

        // SQLite stores u64 bit patterns in signed INTEGER columns; aggregation must decode
        // them as unsigned values and saturate instead of overflowing signed SQL arithmetic.
        conn.execute_batch(
            "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, has_usage, \
                 usage_input_tokens, usage_output_tokens, usage_cache_read_tokens, \
                 usage_cache_write_tokens, usage_reasoning_tokens) VALUES \
                 ('0000000000000001', 4, 7, 8, 1, -1, -1, -1, -1, -1), \
                 ('0000000000000001', 5, 9, 10, 1, -1, -1, -1, -1, -1);",
        )
        .unwrap();

        let counts = prometheus_counts(&conn).unwrap();
        assert_eq!(counts.rounds, 5);
        assert_eq!(counts.tokens.input_tokens, Some(u64::MAX));
        assert_eq!(counts.tokens.output_tokens, Some(u64::MAX));
        assert_eq!(counts.tokens.cache_read_tokens, Some(u64::MAX));
        assert_eq!(counts.tokens.cache_write_tokens, Some(u64::MAX));
        assert_eq!(counts.tokens.reasoning_tokens, Some(u64::MAX));
    }
}
