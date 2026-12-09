//! Query-plan regressions for the hot Task reads and the retention sweeps.
//!
//! Each test plans the exact statement its production path runs, so dropping an index or
//! changing a predicate into a full scan fails here instead of only showing up as latency.

use rusqlite::{params, Connection};

use store::test_support::in_memory_connection;

const T0: i64 = 1_764_070_000_000;
const TERMINAL_RETENTION_MS: i64 = 24 * 60 * 60 * 1_000;

/// Seed Tasks with distinct `(created_at_ms, id)` keys and a mix of live and terminal rows.
fn seed_tasks(conn: &Connection, count: usize) {
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..count {
        tx.execute(
            "INSERT INTO tasks (id, root_task_id, depth, space_id, title, definition_json, \
             status, created_at_ms, updated_at_ms, terminal_at_ms, archived_at_ms) \
             VALUES (?1, ?1, 1, 'general', 't', '{}', ?2, ?3, ?3, ?4, NULL)",
            params![
                format!("task_{index:06}"),
                if index % 2 == 0 { "queued" } else { "finished" },
                T0 + index as i64,
                // Every fourth Task is an unarchived terminal Task the sweep can see.
                (index % 4 == 1).then_some(T0 + index as i64 - TERMINAL_RETENTION_MS - 1),
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

fn seed_receiving_artifacts(conn: &Connection, count: usize) {
    for index in 0..count {
        conn.execute(
            "INSERT INTO task_artifacts \
             (task_id, artifact_id, name, media_type, size_bytes, sha256, received_bytes, \
              created_at_ms, confirmed_at_ms) \
             VALUES ('task_000000', ?1, 'f', NULL, 1, 'x', 1, ?2, NULL)",
            params![format!("art_{index}"), T0 + index as i64],
        )
        .unwrap();
    }
}

fn plan_text(plan: Vec<String>) -> String {
    plan.join("\n")
}

#[test]
fn the_global_task_list_uses_the_created_index_and_never_sorts() {
    let conn = in_memory_connection().unwrap();
    seed_tasks(&conn, 200);
    let plan = plan_text(store::reads::explain_global_task_list(&conn).unwrap());
    assert!(plan.contains("idx_tasks_created"), "{plan}");
    assert!(
        !plan.contains("USE TEMP B-TREE FOR ORDER BY"),
        "the global Task List must not sort: {plan}"
    );
}

#[test]
fn the_snapshot_task_page_uses_the_created_index_and_never_sorts() {
    let conn = in_memory_connection().unwrap();
    seed_tasks(&conn, 200);
    let plan = plan_text(store::task_row::explain_all_task_rows(&conn).unwrap());
    assert!(plan.contains("idx_tasks_created"), "{plan}");
    assert!(
        !plan.contains("USE TEMP B-TREE FOR ORDER BY"),
        "the Snapshot Task page must not sort: {plan}"
    );
}

#[test]
fn the_archival_sweep_uses_the_partial_terminal_index() {
    let conn = in_memory_connection().unwrap();
    seed_tasks(&conn, 200);
    let plan = plan_text(store::tasks::explain_archive_sweep(&conn).unwrap());
    assert!(plan.contains("idx_tasks_archive_sweep"), "{plan}");
}

#[test]
fn the_idempotency_prune_uses_the_created_index() {
    let conn = in_memory_connection().unwrap();
    let plan = plan_text(store::idempotency::explain_prune_idempotency_keys(&conn).unwrap());
    assert!(plan.contains("idx_idempotency_keys_created"), "{plan}");
}

#[test]
fn the_abandoned_artifact_prune_uses_the_partial_receiving_index() {
    let conn = in_memory_connection().unwrap();
    seed_tasks(&conn, 1);
    seed_receiving_artifacts(&conn, 20);
    let plan = plan_text(store::deliverable::explain_prune_artifacts(&conn).unwrap());
    assert!(plan.contains("idx_task_artifacts_receiving"), "{plan}");
}

#[test]
fn the_latest_worker_metric_lookup_seeks_the_primary_key() {
    let conn = in_memory_connection().unwrap();
    let plan = plan_text(store::metrics::explain_latest_sample(&conn).unwrap());
    assert!(plan.contains("SEARCH"), "{plan}");
    assert!(!plan.contains("SCAN worker_metric_samples"), "{plan}");
    assert!(
        !plan.contains("USE TEMP B-TREE FOR ORDER BY"),
        "the latest lookup must seek the primary key, not sort: {plan}"
    );
}
