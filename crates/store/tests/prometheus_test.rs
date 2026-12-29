//! Prometheus `/metrics` store aggregates: zero-safe counts, all Task statuses,
//! multi-Round sums, and missing token fields distinct from observed zeroes.

use protocol::{TaskStatusCounts, Usage};
use rusqlite::params;
use store::stats::prometheus_counts;
use store::test_support::in_memory_connection;

#[test]
fn empty_store_has_zero_task_round_and_token_counts() {
    let conn = in_memory_connection().unwrap();
    let counts = prometheus_counts(&conn).unwrap();

    assert_eq!(counts.tasks, TaskStatusCounts::default());
    assert_eq!(counts.rounds, 0);
    assert_eq!(counts.tokens, Usage::default());
}

#[test]
fn counts_every_status_and_accumulates_multi_round_usage_without_inventing_tokens() {
    let conn = in_memory_connection().unwrap();
    let statuses = [
        "draft",
        "held",
        "queued",
        "starting",
        "running",
        "idle",
        "closing",
        "finished",
        "failed",
        "cancelled",
    ];
    for (index, status) in statuses.iter().enumerate() {
        let id = format!("{:016}", index + 1);
        conn.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms) \
             VALUES (?1, ?1, 1, 'general', 't', '{}', ?2, 1, 1)",
            params![id, status],
        )
        .unwrap();
    }

    // One finished Task owns three Rounds. Missing counters stay absent while an observed
    // zero is preserved as a concrete total.
    conn.execute_batch(
        "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, has_usage, \
             usage_input_tokens, usage_output_tokens, usage_cache_read_tokens, \
             usage_cache_write_tokens, usage_reasoning_tokens) VALUES \
             ('0000000000000008', 1, 1, 2, 1, 10, NULL, 0, NULL, 7), \
             ('0000000000000008', 2, 3, 4, 1, 5, 3, NULL, NULL, NULL), \
             ('0000000000000008', 3, 5, 6, 0, NULL, NULL, NULL, NULL, NULL);",
    )
    .unwrap();

    let counts = prometheus_counts(&conn).unwrap();
    assert_eq!(
        counts.tasks,
        TaskStatusCounts {
            draft: 1,
            held: 1,
            queued: 1,
            starting: 1,
            running: 1,
            idle: 1,
            closing: 1,
            finished: 1,
            failed: 1,
            cancelled: 1,
        }
    );
    assert_eq!(counts.rounds, 3);
    assert_eq!(counts.tokens.input_tokens, Some(15));
    assert_eq!(counts.tokens.output_tokens, Some(3));
    assert_eq!(counts.tokens.cache_read_tokens, Some(0));
    assert_eq!(counts.tokens.cache_write_tokens, None);
    assert_eq!(counts.tokens.reasoning_tokens, Some(7));
}
