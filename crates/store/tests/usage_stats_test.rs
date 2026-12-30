//! Usage and latency aggregation over tasks, claims, and Rounds.

use std::collections::BTreeMap;

use protocol::{
    RoundDurationPercentiles, SpaceId, TokenTotals, Usage, UsageRoundAggregate, UsageStatsQuery,
    UsageStatsResponse, UsageTaskCounts, WorkerId, WorkerUsage,
};
use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection};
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
    for (worker, token) in [(WORKER_A, "token-a"), (WORKER_B, "token-b")] {
        conn.execute(
            "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, \
             created_at_ms) VALUES (?1, ?2, 0, 'approved', 'worker', 0)",
            params![worker, token],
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
    assert_eq!(stats.tokens.output_tokens, None);
    assert_eq!(stats.tokens.cache_read_tokens, None);
    assert_eq!(stats.tokens.cache_write_tokens, None);
    assert_eq!(stats.tokens.reasoning_tokens, None);
    assert_eq!(stats.tokens.cache_hit_rate, None, "no zero denominator");
    assert_eq!(stats.rounds.tool_duration_ms, None);
    assert_eq!(stats.rounds.tool_call_count, None);
    assert_eq!(stats.rounds.tool_error_count, None);
    assert_eq!(stats.rounds.tool_latency_share, None);
    assert_eq!(stats.rounds.tool_error_rate, None);
    assert!(stats.workers.is_empty());
    assert!(stats.models.is_empty());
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
fn models_group_across_workers_but_not_harnesses() {
    let conn = in_memory_connection().unwrap();
    seed(&conn);
    conn.execute("UPDATE task_claims SET run_json = json_object('model', 'shared') WHERE task_id != 'T000000000000005'", []).unwrap();
    conn.execute(
        "UPDATE task_claims SET executor_kind = 'pi' WHERE task_id = 'T000000000000002'",
        [],
    )
    .unwrap();
    let stats = store::usage_stats::usage_stats(&conn, &UsageStatsQuery::default(), T0).unwrap();
    let [unknown, claude, pi] = stats.models.as_slice() else {
        panic!("{:?}", stats.models)
    };
    assert_eq!(unknown.model, None);
    assert_eq!(
        (
            unknown.tasks,
            unknown.settled_rounds,
            unknown.median_duration_ms
        ),
        (1, 0, None)
    );
    assert_eq!(claude.model.as_deref(), Some("shared"));
    assert_eq!(claude.executor_kind, protocol::ExecutorKind::Claude);
    assert_eq!(
        (
            claude.tasks,
            claude.settled_rounds,
            claude.median_duration_ms
        ),
        (2, 3, Some(4000))
    );
    assert_eq!(claude.tokens.cache_hit_rate, Some(0.75));
    assert_eq!(pi.executor_kind, protocol::ExecutorKind::Pi);
    assert_eq!(
        (pi.tasks, pi.settled_rounds, pi.median_duration_ms),
        (1, 1, Some(3000))
    );
    assert_eq!(pi.tokens.output_tokens, Some(10));
    assert_eq!(pi.tokens.cache_hit_rate, None);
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

    let empty_space = store::usage_stats::usage_stats(
        &conn,
        &UsageStatsQuery {
            space_id: Some(SpaceId::new("quiet")),
            since_ms: None,
        },
        T0,
    )
    .unwrap();
    assert_eq!(empty_space.tasks, UsageTaskCounts::default());
    assert_eq!(empty_space.rounds.total, 0);
    assert_eq!(
        empty_space.rounds.duration_ms,
        RoundDurationPercentiles::default()
    );
    assert_eq!(empty_space.tokens, TokenTotals::default());
    assert!(empty_space.workers.is_empty());

    // One millisecond above T3's creation time excludes T3 while keeping the exact
    // inclusive lower bound covered above.
    let after_boundary = store::usage_stats::usage_stats(
        &conn,
        &UsageStatsQuery {
            space_id: None,
            since_ms: Some(T0 + 2_001),
        },
        T0,
    )
    .unwrap();
    assert_eq!(
        after_boundary.tasks,
        UsageTaskCounts {
            total: 2,
            finished: 1,
            failed: 0,
            cancelled: 0,
        }
    );
    assert_eq!(after_boundary.rounds.total, 0);
    assert_eq!(
        after_boundary.rounds.duration_ms,
        RoundDurationPercentiles::default()
    );
    assert_eq!(after_boundary.tokens, TokenTotals::default());
    assert_eq!(
        after_boundary
            .workers
            .iter()
            .map(|worker| (worker.worker_id.as_str(), worker.tasks))
            .collect::<Vec<_>>(),
        [(WORKER_B, 1)]
    );
}

#[test]
fn percentiles_use_nearest_rank_over_settled_rounds_only() {
    let conn = in_memory_connection().unwrap();
    insert_task(&conn, "T000000000000020", "general", Some("running"), T0);

    // Sorted durations are 1, 2, 4, ..., 524288 ms. Nearest-rank p50 is 512 and p90 is
    // 131072; linear interpolation would instead produce 768 and 152043.5.
    let exponents = [
        16, 2, 9, 19, 5, 12, 0, 18, 7, 14, 3, 10, 1, 6, 13, 4, 11, 8, 17, 15,
    ];
    for (index, exponent) in exponents.iter().enumerate() {
        let started = T0 + (index as i64 + 1) * 1_000_000;
        insert_round(
            &conn,
            "T000000000000020",
            index as u32 + 1,
            started,
            Some(started + (1_u64 << exponent) as i64),
            None,
        );
    }
    insert_round(
        &conn,
        "T000000000000020",
        21,
        T0 + 21 * 1_000_000,
        None,
        None,
    );

    let stats = store::usage_stats::usage_stats(&conn, &UsageStatsQuery::default(), T0).unwrap();
    assert_eq!(stats.tasks.total, 1);
    assert_eq!(stats.tasks.finished, 0);
    assert_eq!(stats.rounds.total, 21, "open Rounds still count in total");
    assert_eq!(
        stats.rounds.duration_ms,
        RoundDurationPercentiles {
            median: Some(512),
            p90: Some(131_072),
            max: Some(524_288),
        }
    );
    assert_eq!(stats.tokens, TokenTotals::default());
}

#[test]
fn missing_token_fields_stay_null_while_observed_zeroes_stay_concrete() {
    let conn = in_memory_connection().unwrap();
    insert_task(&conn, "T000000000000030", "general", Some("finished"), T0);
    insert_round(
        &conn,
        "T000000000000030",
        1,
        T0 + 10,
        Some(T0 + 20),
        Some([None, Some(4), Some(0), None, None]),
    );
    insert_round(
        &conn,
        "T000000000000030",
        2,
        T0 + 30,
        Some(T0 + 40),
        Some([None, None, None, Some(0), None]),
    );

    let stats = store::usage_stats::usage_stats(&conn, &UsageStatsQuery::default(), T0).unwrap();
    assert_eq!(stats.tokens.input_tokens, None);
    assert_eq!(stats.tokens.output_tokens, Some(4));
    assert_eq!(stats.tokens.cache_read_tokens, Some(0));
    assert_eq!(stats.tokens.cache_write_tokens, Some(0));
    assert_eq!(stats.tokens.reasoning_tokens, None);
    assert_eq!(
        stats.tokens.cache_hit_rate, None,
        "an unknown input total prevents a cache hit rate"
    );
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

fn oracle_usage_stats(
    conn: &Connection,
    query: &UsageStatsQuery,
    now_ms: i64,
) -> UsageStatsResponse {
    let mut clauses = Vec::new();
    let mut values = Vec::<Value>::new();
    if let Some(space_id) = &query.space_id {
        clauses.push("t.space_id = ?");
        values.push(space_id.as_str().to_string().into());
    }
    if let Some(since_ms) = query.since_ms {
        clauses.push("t.created_at_ms >= ?");
        values.push(since_ms.into());
    }
    let filter = if clauses.is_empty() {
        "1".to_string()
    } else {
        clauses.join(" AND ")
    };
    let sql = format!(
        "SELECT r.usage_input_tokens, r.usage_output_tokens, r.usage_cache_read_tokens, \
         r.usage_cache_write_tokens, r.usage_reasoning_tokens, t.id, t.status, c.worker_id, \
         r.started_at_ms, r.ended_at_ms, r.tool_duration_ms, r.tool_call_count, r.tool_error_count \
         FROM tasks t LEFT JOIN task_claims c ON c.task_id = t.id \
         LEFT JOIN task_rounds r ON r.task_id = t.id WHERE {filter} \
         ORDER BY t.created_at_ms, t.id, r.number"
    );
    let mut stmt = conn.prepare(&sql).unwrap();
    let mut rows = stmt.query(params_from_iter(values.iter())).unwrap();
    let mut tasks = UsageTaskCounts::default();
    let mut rounds = 0_u64;
    let mut durations = Vec::new();
    let mut tool_duration_ms = None;
    let mut tool_call_count = None;
    let mut tool_error_count = None;
    let mut reported_round_duration_ms = 0_u64;
    let mut usage = Usage::default();
    let mut per_worker: BTreeMap<WorkerId, (u64, Usage)> = BTreeMap::new();
    let mut last_task = None;
    let mut current_worker = None;
    while let Some(row) = rows.next().unwrap() {
        let task_id: String = row.get(5).unwrap();
        if last_task.as_ref() != Some(&task_id) {
            last_task = Some(task_id);
            let status: String = row.get(6).unwrap();
            match status.as_str() {
                "finished" => tasks.finished += 1,
                "failed" => tasks.failed += 1,
                "cancelled" => tasks.cancelled += 1,
                "draft" | "held" | "queued" | "starting" | "running" | "idle" | "closing" => {}
                _ => panic!("unknown stored task status {status}"),
            }
            tasks.total += 1;
            current_worker = row.get::<_, Option<String>>(7).unwrap().map(|raw| {
                let worker_id = WorkerId::new(raw).unwrap();
                per_worker.entry(worker_id.clone()).or_default().0 += 1;
                worker_id
            });
        }
        let Some(start) = row.get::<_, Option<i64>>(8).unwrap() else {
            continue;
        };
        rounds += 1;
        let tokens = Usage {
            input_tokens: row.get::<_, Option<i64>>(0).unwrap().map(|n| n as u64),
            output_tokens: row.get::<_, Option<i64>>(1).unwrap().map(|n| n as u64),
            cache_read_tokens: row.get::<_, Option<i64>>(2).unwrap().map(|n| n as u64),
            cache_write_tokens: row.get::<_, Option<i64>>(3).unwrap().map(|n| n as u64),
            reasoning_tokens: row.get::<_, Option<i64>>(4).unwrap().map(|n| n as u64),
        };
        usage.accumulate(&tokens);
        if let Some(worker_id) = &current_worker {
            per_worker.get_mut(worker_id).unwrap().1.accumulate(&tokens);
        }
        if let Some(end) = row.get::<_, Option<i64>>(9).unwrap() {
            let duration = u64::try_from(end.saturating_sub(start)).unwrap_or(0);
            durations.push(duration);
            if let (Some(ms), Some(calls), Some(errors)) = (
                row.get::<_, Option<i64>>(10).unwrap(),
                row.get::<_, Option<i64>>(11).unwrap(),
                row.get::<_, Option<i64>>(12).unwrap(),
            ) {
                tool_duration_ms =
                    Some(tool_duration_ms.unwrap_or(0_u64).saturating_add(ms as u64));
                tool_call_count = Some(
                    tool_call_count
                        .unwrap_or(0_u64)
                        .saturating_add(calls as u64),
                );
                tool_error_count = Some(
                    tool_error_count
                        .unwrap_or(0_u64)
                        .saturating_add(errors as u64),
                );
                reported_round_duration_ms = reported_round_duration_ms.saturating_add(duration);
            }
        }
    }
    let tool_latency_share = tool_duration_ms.and_then(|duration| {
        (reported_round_duration_ms > 0)
            .then(|| (duration as f64 / reported_round_duration_ms as f64).clamp(0.0, 1.0))
    });
    let tool_error_rate = match (tool_error_count, tool_call_count) {
        (Some(errors), Some(calls)) if calls > 0 => Some(errors as f64 / calls as f64),
        _ => None,
    };
    let settled_rounds = durations.len() as u64;
    let duration_ms = oracle_percentiles(durations);
    UsageStatsResponse {
        generated_at_ms: now_ms,
        since_ms: query.since_ms,
        space_id: query.space_id.clone(),
        tasks,
        rounds: UsageRoundAggregate {
            total: rounds,
            duration_ms,
            tool_duration_ms,
            tool_call_count,
            tool_error_count,
            tool_latency_share,
            tool_error_rate,
        },
        tokens: TokenTotals::from_usage(usage),
        models: vec![protocol::ModelUsage {
            model: None,
            executor_kind: protocol::ExecutorKind::Claude,
            tasks: per_worker.values().map(|(count, _)| count).sum(),
            settled_rounds,
            median_duration_ms: duration_ms.median,
            tokens: TokenTotals::from_usage(usage),
        }],
        workers: per_worker
            .into_iter()
            .map(|(worker_id, (tasks, usage))| WorkerUsage {
                worker_id,
                tasks,
                tokens: TokenTotals::from_usage(usage),
            })
            .collect(),
    }
}

fn oracle_percentiles(mut durations: Vec<u64>) -> RoundDurationPercentiles {
    if durations.is_empty() {
        return RoundDurationPercentiles::default();
    }
    durations.sort_unstable();
    let rank =
        |percent: usize| ((percent * durations.len()).div_ceil(100)).clamp(1, durations.len());
    RoundDurationPercentiles {
        median: Some(durations[rank(50) - 1]),
        p90: Some(durations[rank(90) - 1]),
        max: durations.last().copied(),
    }
}

#[test]
fn grouped_sql_matches_row_oracle_for_full_multi_entity_cohort() {
    let conn = in_memory_connection().unwrap();
    seed(&conn);
    insert_task(&conn, "T000000000000006", "ops", Some("idle"), T0 + 5_000);
    insert_claim(&conn, "T000000000000006", WORKER_B, "slot-3");
    insert_round(
        &conn,
        "T000000000000006",
        1,
        T0 + 6_000,
        Some(T0 + 9_500),
        Some([Some(7), None, Some(11), Some(13), None]),
    );
    insert_round(
        &conn,
        "T000000000000006",
        2,
        T0 + 10_000,
        Some(T0 + 8_000),
        Some([None, Some(17), None, Some(19), Some(21)]),
    );
    insert_round(
        &conn,
        "T000000000000006",
        3,
        T0 + 11_000,
        None,
        Some([Some(100), Some(200), None, None, None]),
    );
    conn.execute(
        "UPDATE task_rounds SET tool_duration_ms = CASE number \
             WHEN 1 THEN 2500 WHEN 2 THEN 1500 WHEN 3 THEN 2000 ELSE 0 END, \
             tool_call_count = CASE number WHEN 1 THEN 4 WHEN 2 THEN 2 WHEN 3 THEN 1 ELSE 0 END, \
             tool_error_count = CASE number WHEN 1 THEN 1 WHEN 2 THEN 1 WHEN 3 THEN 0 ELSE 0 END \
         WHERE task_id = 'T000000000000001'",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_rounds SET tool_duration_ms = 1000, tool_call_count = 3, \
         tool_error_count = 0 WHERE task_id = 'T000000000000006' AND number = 1",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_rounds SET tool_duration_ms = 0, tool_call_count = 0, \
         tool_error_count = 0 WHERE task_id = 'T000000000000006' AND number = 2",
        [],
    )
    .unwrap();
    conn.execute(
        "UPDATE task_rounds SET tool_duration_ms = 9999, tool_call_count = 9, \
         tool_error_count = 9 WHERE task_id = 'T000000000000006' AND number = 3",
        [],
    )
    .unwrap();

    let queries = [
        UsageStatsQuery::default(),
        UsageStatsQuery {
            space_id: Some(SpaceId::new("ops")),
            since_ms: None,
        },
        UsageStatsQuery {
            space_id: None,
            since_ms: Some(T0 + 2_000),
        },
        UsageStatsQuery {
            space_id: Some(SpaceId::new("ops")),
            since_ms: Some(T0 + 2_000),
        },
    ];
    let full = oracle_usage_stats(&conn, &queries[0], T0 + 20_000);
    assert_eq!(full.rounds.tool_duration_ms, Some(5_000));
    assert_eq!(full.rounds.tool_call_count, Some(9));
    assert_eq!(full.rounds.tool_error_count, Some(2));
    for query in queries {
        let actual = store::usage_stats::usage_stats(&conn, &query, T0 + 20_000).unwrap();
        let expected = oracle_usage_stats(&conn, &query, T0 + 20_000);
        assert_eq!(actual, expected, "query: {query:?}");
    }
}
