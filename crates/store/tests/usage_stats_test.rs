//! Usage and latency aggregation over tasks, claims, and Rounds.

use protocol::{SpaceId, UsageStatsQuery};
use rusqlite::{params, Connection};
use store::test_support::in_memory_connection;

const T0: i64 = 1_764_070_000_000;
const WORKER_A: &str = "0000000000000000";
const WORKER_B: &str = "1111111111111111";

fn insert_task(conn: &Connection, id: &str, space: &str, status: Option<&str>, created_at_ms: i64) {
    conn.execute(
        "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, status, \
         created_at_ms, updated_at_ms) VALUES (?1, ?1, 1, ?2, 't', '{}', ?3, ?4, ?4)",
        params![id, space, status, created_at_ms],
    )
    .unwrap();
}

fn insert_claim(conn: &Connection, task_id: &str, worker_id: &str, slot: &str) {
    conn.execute(
        "INSERT INTO task_claims (task_id, worker_id, slot_id, executor_kind, claimed_at_ms, \
         claimed_context_json) VALUES (?1, ?2, ?3, 'claude', ?4, '{}')",
        params![task_id, worker_id, slot, T0],
    )
    .unwrap();
}

fn insert_round(
    conn: &Connection,
    task_id: &str,
    number: u32,
    started_at_ms: i64,
    ended_at_ms: Option<i64>,
    usage: Option<[Option<u64>; 5]>,
) {
    let columns = usage.unwrap_or([None; 5]);
    let to_sql = |value: Option<u64>| value.map(|value| value as i64);
    conn.execute(
        "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason, has_usage, \
         usage_input_tokens, usage_output_tokens, usage_cache_read_tokens, \
         usage_cache_write_tokens, usage_reasoning_tokens) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        params![
            task_id,
            i64::from(number),
            started_at_ms,
            ended_at_ms,
            ended_at_ms.map(|_| "idle"),
            usage.is_some(),
            to_sql(columns[0]),
            to_sql(columns[1]),
            to_sql(columns[2]),
            to_sql(columns[3]),
            to_sql(columns[4]),
        ],
    )
    .unwrap();
}

fn seed(conn: &Connection) {
    conn.execute(
        "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) VALUES ('ops', 'Ops', 0, 0)",
        [],
    )
    .unwrap();
    for worker in [WORKER_A, WORKER_B] {
        conn.execute(
            "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, \
             created_at_ms) VALUES (?1, 'x', 0, 'approved', 'worker', 0)",
            params![worker],
        )
        .unwrap();
    }

    // T1: finished, old, general, Worker A, two settled Rounds.
    insert_task(conn, "T000000000000001", "general", Some("finished"), T0);
    // T2: failed, ops, Worker A, one settled + one open Round, partial usage.
    insert_task(conn, "T000000000000002", "ops", Some("failed"), T0 + 1_000);
    // T3: cancelled, ops, Worker B, one settled Round with observed zeroes.
    insert_task(
        conn,
        "T000000000000003",
        "ops",
        Some("cancelled"),
        T0 + 2_000,
    );
    // T4: queued, ops, unclaimed.
    insert_task(conn, "T000000000000004", "ops", Some("queued"), T0 + 3_000);
    // T5: finished with no Rounds (definite no-launch), general, Worker B.
    insert_task(
        conn,
        "T000000000000005",
        "general",
        Some("finished"),
        T0 + 4_000,
    );

    insert_claim(conn, "T000000000000001", WORKER_A, "slot-1");
    insert_claim(conn, "T000000000000002", WORKER_A, "slot-2");
    insert_claim(conn, "T000000000000003", WORKER_B, "slot-1");
    insert_claim(conn, "T000000000000005", WORKER_B, "slot-2");

    insert_round(
        conn,
        "T000000000000001",
        1,
        T0 + 1_000,
        Some(T0 + 11_000),
        Some([Some(100), Some(50), Some(300), Some(10), None]),
    );
    insert_round(
        conn,
        "T000000000000001",
        2,
        T0 + 12_000,
        Some(T0 + 16_000),
        Some([Some(50), Some(25), Some(150), None, Some(5)]),
    );
    insert_round(
        conn,
        "T000000000000002",
        1,
        T0 + 2_000,
        Some(T0 + 5_000),
        Some([None, Some(10), None, None, None]),
    );
    insert_round(conn, "T000000000000002", 2, T0 + 6_000, None, None);
    insert_round(
        conn,
        "T000000000000003",
        1,
        T0 + 7_000,
        Some(T0 + 9_000),
        Some([Some(0), Some(0), Some(0), Some(0), Some(0)]),
    );
}

#[test]
fn empty_database_is_zero_safe() {
    let conn = in_memory_connection().unwrap();
    let stats = store::usage_stats::usage_stats(&conn, &UsageStatsQuery::default(), T0).unwrap();
    assert_eq!(stats.tasks, protocol::UsageTaskCounts::default());
    assert_eq!(stats.rounds.total, 0);
    assert_eq!(
        stats.rounds.duration_ms,
        protocol::RoundDurationPercentiles::default()
    );
    assert_eq!(stats.tokens.input_tokens, None);
    assert_eq!(stats.tokens.cache_hit_rate, None, "no zero denominator");
    assert_eq!(stats.rounds.tool_duration_ms, None);
    assert_eq!(stats.rounds.tool_latency_share, None);
    assert_eq!(stats.rounds.tool_error_rate, None);
    assert!(stats.workers.is_empty());
}

#[test]
fn tool_metrics_aggregate_over_settled_reported_rounds_only() {
    let conn = in_memory_connection().unwrap();
    seed(&conn);
    conn.execute(
        "UPDATE task_rounds SET tool_duration_ms = 2500, tool_call_count = 4, \
         tool_error_count = 1 WHERE task_id = 'T000000000000001' AND number = 1",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_rounds SET tool_duration_ms = 1500, tool_call_count = 2, \
         tool_error_count = 1 WHERE task_id = 'T000000000000002' AND number = 1",
        [],
    )
    .unwrap();
    // An open Round carrying a value is not a settled Round observation.
    conn.execute(
        "UPDATE task_rounds SET tool_duration_ms = 2000, tool_call_count = 1, \
         tool_error_count = 0 WHERE task_id = 'T000000000000002' AND number = 2",
        [],
    )
    .unwrap();

    let stats =
        store::usage_stats::usage_stats(&conn, &UsageStatsQuery::default(), T0 + 9_000).unwrap();
    assert_eq!(stats.rounds.tool_duration_ms, Some(4_000));
    assert_eq!(stats.rounds.tool_call_count, Some(6));
    assert_eq!(stats.rounds.tool_error_count, Some(2));
    let share = stats.rounds.tool_latency_share.expect("latency share");
    assert!((share - 4_000.0 / 13_000.0).abs() < 1e-9, "{share}");
    let rate = stats.rounds.tool_error_rate.expect("error rate");
    assert!((rate - 2.0 / 6.0).abs() < 1e-9, "{rate}");
}

#[test]
fn aggregates_tasks_rounds_tokens_percentiles_and_workers() {
    let conn = in_memory_connection().unwrap();
    seed(&conn);

    let stats =
        store::usage_stats::usage_stats(&conn, &UsageStatsQuery::default(), T0 + 9_000).unwrap();
    assert_eq!(stats.generated_at_ms, T0 + 9_000);
    assert_eq!(stats.since_ms, None);
    assert_eq!(
        stats.tasks,
        protocol::UsageTaskCounts {
            total: 5,
            finished: 2,
            failed: 1,
            cancelled: 1,
        },
        "active Tasks stay in total"
    );
    assert_eq!(stats.rounds.total, 5, "open Rounds count toward the total");
    // Settled durations: 2000, 3000, 4000, 10000 -> nearest-rank median 3000, p90 10000.
    assert_eq!(stats.rounds.duration_ms.median, Some(3_000));
    assert_eq!(stats.rounds.duration_ms.p90, Some(10_000));
    assert_eq!(stats.rounds.duration_ms.max, Some(10_000));
    assert_eq!(stats.tokens.input_tokens, Some(150));
    assert_eq!(stats.tokens.output_tokens, Some(85));
    assert_eq!(stats.tokens.cache_read_tokens, Some(450));
    assert_eq!(stats.tokens.cache_write_tokens, Some(10));
    assert_eq!(stats.tokens.reasoning_tokens, Some(5));
    assert_eq!(stats.tokens.cache_hit_rate, Some(0.75));

    assert_eq!(stats.workers.len(), 2);
    let worker_a = &stats.workers[0];
    assert_eq!(worker_a.worker_id.as_str(), WORKER_A);
    assert_eq!(worker_a.tasks, 2);
    assert_eq!(worker_a.tokens.input_tokens, Some(150));
    assert_eq!(worker_a.tokens.output_tokens, Some(85));
    assert_eq!(worker_a.tokens.cache_hit_rate, Some(0.75));
    let worker_b = &stats.workers[1];
    assert_eq!(worker_b.worker_id.as_str(), WORKER_B);
    assert_eq!(worker_b.tasks, 2);
    assert_eq!(worker_b.tokens.input_tokens, Some(0));
    assert_eq!(worker_b.tokens.cache_hit_rate, None);
}

#[test]
fn space_and_since_filters_select_one_task_cohort() {
    let conn = in_memory_connection().unwrap();
    seed(&conn);

    let ops = store::usage_stats::usage_stats(
        &conn,
        &UsageStatsQuery {
            space_id: Some(SpaceId::new("ops")),
            since_ms: None,
        },
        T0,
    )
    .unwrap();
    assert_eq!(ops.tasks.total, 3);
    assert_eq!(ops.tasks.finished, 0);
    assert_eq!(ops.tasks.failed, 1);
    assert_eq!(ops.tasks.cancelled, 1);
    assert_eq!(ops.rounds.total, 3);
    // Durations 2000, 3000 -> nearest-rank median 2000, p90 3000.
    assert_eq!(ops.rounds.duration_ms.median, Some(2_000));
    assert_eq!(ops.rounds.duration_ms.p90, Some(3_000));
    assert_eq!(ops.tokens.input_tokens, Some(0));
    assert_eq!(ops.tokens.output_tokens, Some(10));
    assert_eq!(ops.tokens.cache_hit_rate, None);
    assert_eq!(
        ops.workers
            .iter()
            .map(|worker| (worker.worker_id.as_str(), worker.tasks))
            .collect::<Vec<_>>(),
        [(WORKER_A, 1), (WORKER_B, 1)]
    );

    let recent = store::usage_stats::usage_stats(
        &conn,
        &UsageStatsQuery {
            space_id: None,
            since_ms: Some(T0 + 2_000),
        },
        T0,
    )
    .unwrap();
    assert_eq!(
        recent.tasks.total, 3,
        "T3, T4, and T5 were created at/after the bound"
    );
    assert_eq!(recent.tasks.finished, 1);
    assert_eq!(recent.tasks.cancelled, 1);
    assert_eq!(recent.rounds.total, 1);
    assert_eq!(recent.rounds.duration_ms.median, Some(2_000));
    assert_eq!(recent.rounds.duration_ms.p90, Some(2_000));
    assert_eq!(
        recent
            .workers
            .iter()
            .map(|worker| (worker.worker_id.as_str(), worker.tasks))
            .collect::<Vec<_>>(),
        [(WORKER_B, 2)]
    );

    let combined = store::usage_stats::usage_stats(
        &conn,
        &UsageStatsQuery {
            space_id: Some(SpaceId::new("ops")),
            since_ms: Some(T0 + 2_000),
        },
        T0,
    )
    .unwrap();
    assert_eq!(combined.tasks.total, 2);
    assert_eq!(combined.tasks.cancelled, 1);
    assert_eq!(combined.rounds.total, 1);
}

#[test]
fn tied_creation_times_keep_claims_distinct_and_unsigned_totals_saturate() {
    let conn = in_memory_connection().unwrap();
    seed(&conn);
    conn.execute("UPDATE tasks SET created_at_ms = ?1", [T0])
        .unwrap();
    insert_round(
        &conn,
        "T000000000000001",
        3,
        T0 + 17_000,
        Some(T0 + 18_000),
        Some([Some(u64::MAX), None, None, None, Some(0)]),
    );
    let stats = store::usage_stats::usage_stats(&conn, &UsageStatsQuery::default(), T0).unwrap();
    let metrics = store::stats::prometheus_counts(&conn).unwrap();
    assert_eq!(stats.tasks.total, 5);
    assert_eq!(stats.rounds.total, 6);
    assert_eq!(metrics.rounds, stats.rounds.total);
    assert_eq!(metrics.tokens.input_tokens, Some(u64::MAX));
    assert_eq!(stats.tokens.input_tokens, metrics.tokens.input_tokens);
    assert_eq!(stats.workers[0].tasks, 2);
    assert_eq!(stats.workers[0].tokens.input_tokens, Some(u64::MAX));
    assert_eq!(stats.workers[1].tasks, 2);
    assert_eq!(stats.workers[1].tokens.input_tokens, Some(0));
}

#[test]
fn oldest_queued_time_includes_blocked_tasks_and_pending_excludes_revoked() {
    let conn = in_memory_connection().unwrap();
    seed(&conn);
    conn.execute(
        "UPDATE workers SET approval = 'pending', revoked = (worker_id = ?1)",
        [WORKER_A],
    )
    .unwrap();
    insert_task(&conn, "T000000000000006", "ops", Some("queued"), T0);
    conn.execute(
        "INSERT INTO task_dependencies (task_id, depends_on_task_id, condition)
         VALUES ('T000000000000006', 'T000000000000004', 'finished')",
        [],
    )
    .unwrap();
    let stats = store::stats::stats(&conn, &Default::default(), T0 + 4000).unwrap();
    assert_eq!(stats.workers.pending_approval, 1);
    assert_eq!(stats.workers.offline, 2);
    assert_eq!(stats.queued.count, 2);
    assert_eq!(stats.queued.dependency_ready, 1);
    assert_eq!(stats.queued.oldest_queued_for_ms, Some(4000));
}
