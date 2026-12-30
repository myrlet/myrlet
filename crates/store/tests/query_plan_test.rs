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
             (task_id, artifact_id, name, media_type, size_bytes, sha256, \
              created_at_ms, confirmed_at_ms) \
             VALUES ('task_000000', ?1, 'f', NULL, 1, 'x', ?2, NULL)",
            params![format!("art_{index}"), T0 + index as i64],
        )
        .unwrap();
    }
}

fn seed_auth_rows(conn: &Connection, count: usize) {
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..count {
        tx.execute(
            "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, \
             created_at_ms) VALUES (?1, ?2, 0, 'approved', 'worker', ?3)",
            params![
                format!("worker_{index:06}"),
                format!("token_{index:06}"),
                T0 + index as i64
            ],
        )
        .unwrap();
        tx.execute(
            "INSERT INTO enrollment_codes (code_sha256, suggested_worker_id, auto_approve, \
             expires_at_ms, consumed_at_ms, created_at_ms) VALUES (?1, NULL, 0, ?2, ?3, ?4)",
            params![
                format!("code_{index:06}"),
                T0 + index as i64,
                (index % 2 == 0).then_some(T0 + index as i64 - 10),
                T0,
            ],
        )
        .unwrap();
    }
    tx.commit().unwrap();
}

fn plan_text(plan: Vec<String>) -> String {
    plan.join("\n")
}

fn assert_index_search_without_scan(plan: &str, expected: &str) {
    assert!(
        plan.lines().any(|line| line.contains(expected)),
        "expected {expected} in query plan: {plan}"
    );
    assert!(
        !plan.lines().any(|line| line.contains("SCAN ")),
        "unexpected scan in query plan: {plan}"
    );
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
fn the_queued_claim_scan_uses_the_priority_index_and_never_sorts() {
    let conn = in_memory_connection().unwrap();
    seed_tasks(&conn, 200);
    let plan = plan_text(store::reads::explain_queued_scan(&conn).unwrap());
    assert!(plan.contains("idx_tasks_queued_order"), "{plan}");
    assert!(
        !plan.contains("USE TEMP B-TREE FOR ORDER BY"),
        "the queued claim scan must not sort: {plan}"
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
fn the_archive_retention_sweep_searches_the_unpruned_partial_index() {
    let conn = in_memory_connection().unwrap();
    let plan = plan_text(store::archive::explain_prune_archives(&conn).unwrap());
    assert_index_search_without_scan(
        &plan,
        "SEARCH task_archives USING INDEX idx_task_archives_unpruned_confirmed",
    );
}

#[test]
fn the_inbox_summary_searches_the_partial_task_index_without_full_scans() {
    let conn = in_memory_connection().unwrap();
    let plan = plan_text(store::inbox::explain_inbox_summary(&conn).unwrap());
    assert_index_search_without_scan(&plan, "SEARCH m USING INDEX idx_messages_inbox_task");
    assert_index_search_without_scan(
        &plan,
        "SEARCH a USING COVERING INDEX sqlite_autoindex_inbox_answers_1",
    );
}

#[test]
fn the_space_filtered_inbox_summary_seeks_space_and_task_without_full_scans() {
    let conn = in_memory_connection().unwrap();
    let plan = plan_text(store::inbox::explain_inbox_summary_for_space(&conn).unwrap());
    assert_index_search_without_scan(
        &plan,
        "SEARCH m USING INDEX idx_messages_inbox_space_task (space_id=? AND task_id>?)",
    );
    assert_index_search_without_scan(
        &plan,
        "SEARCH a USING COVERING INDEX sqlite_autoindex_inbox_answers_1",
    );
}

#[test]
fn worker_bearer_auth_seeks_the_unique_token_index_without_a_scan() {
    let conn = in_memory_connection().unwrap();
    seed_auth_rows(&conn, 200);
    let plan = plan_text(store::enrollment::explain_authenticate_worker(&conn).unwrap());
    assert_index_search_without_scan(&plan, "SEARCH workers USING INDEX idx_workers_token_sha256");
}

#[test]
fn pairing_code_redemption_seeks_the_primary_key_without_a_scan() {
    let conn = in_memory_connection().unwrap();
    seed_auth_rows(&conn, 200);
    let plan = plan_text(store::enrollment::explain_redeem_pairing_code(&conn).unwrap());
    assert_index_search_without_scan(
        &plan,
        "SEARCH enrollment_codes USING INDEX sqlite_autoindex_enrollment_codes_1",
    );
}

#[test]
fn enrollment_retention_prune_seeks_both_indexes_without_a_scan() {
    let conn = in_memory_connection().unwrap();
    seed_auth_rows(&conn, 200);
    let plan = plan_text(store::enrollment::explain_prune_enrollment_codes(&conn).unwrap());
    assert_index_search_without_scan(
        &plan,
        "SEARCH enrollment_codes USING INDEX idx_enrollment_codes_expires_at",
    );
    assert_index_search_without_scan(
        &plan,
        "SEARCH enrollment_codes USING INDEX idx_enrollment_codes_consumed_at",
    );
}

#[test]
fn filtered_pages_seek_past_tied_timestamps_without_sorting_or_skipping_tasks() {
    use protocol::{SpaceId, TaskListQuery, TaskStatus};
    use store::reads::{explain_task_list, list_tasks};

    let conn = in_memory_connection().unwrap();
    // 1,200 Tasks in general, plus an interleaved Space. Each timestamp spans several IDs.
    conn.execute_batch(
        "INSERT INTO spaces VALUES ('other','Other',0,0);
         WITH RECURSIVE n(i) AS (VALUES(1) UNION ALL SELECT i+1 FROM n WHERE i<1800)
         INSERT INTO tasks(id,root_task_id,depth,space_id,title,definition_json,status,created_at_ms,updated_at_ms)
         SELECT printf('%016d',i),printf('%016d',i),1,CASE WHEN i%3=0 THEN 'other' ELSE 'general' END,
                't','{}',CASE WHEN i%5=0 THEN 'cancelled' ELSE 'finished' END,i/8,i/8 FROM n;
         WITH RECURSIVE r(n) AS (VALUES(1) UNION ALL SELECT n+1 FROM r WHERE n<12)
         INSERT INTO task_rounds(task_id,number,started_at_ms,ended_at_ms,reason)
         SELECT id,n,n*10,n*10+1,'closed' FROM tasks CROSS JOIN r WHERE status='finished';
         INSERT INTO task_activity(task_id,seq,payload_json) SELECT task_id,number,'{}' FROM task_rounds;",
    ).unwrap();
    let mut query = TaskListQuery {
        space_id: Some(SpaceId::new("general")),
        limit: Some(37),
        ..Default::default()
    };
    let mut seen = Vec::new();
    loop {
        let plan = plan_text(explain_task_list(&conn, &query).unwrap());
        assert!(
            plan.contains("SEARCH t USING INDEX idx_tasks_space_created"),
            "{plan}"
        );
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
        if query.cursor.is_some() {
            assert!(plan.contains("(created_at_ms,id)<"), "{plan}");
        }
        let page = list_tasks(&conn, &query).unwrap();
        assert_eq!(page.total_tasks, 1200);
        for task in page.tasks {
            let expected = if task.status == TaskStatus::Finished {
                12
            } else {
                0
            };
            assert_eq!(task.activity_count, expected);
            assert_eq!(u64::from(task.rounds.observed), expected);
            seen.push(task.id.as_str().to_owned());
        }
        assert!(seen.len() <= 1200);
        assert_eq!(page.next_cursor.is_some(), page.truncated);
        if !page.truncated {
            break;
        }
        query.cursor = page.next_cursor;
    }
    let expected: Vec<_> = (1..=1800)
        .rev()
        .filter(|i| i % 3 != 0)
        .map(|i| format!("{i:016}"))
        .collect();
    assert_eq!(seen, expected);

    query.space_id = None;
    for (status, index) in [
        (None, "idx_tasks_created"),
        (Some(TaskStatus::Finished), "idx_tasks_status_created_id"),
    ] {
        query.status = status;
        let plan = plan_text(explain_task_list(&conn, &query).unwrap());
        assert!(
            plan.contains(&format!("SEARCH t USING INDEX {index} ")),
            "{plan}"
        );
        assert!(
            plan.contains("(created_at_ms,id)<") && !plan.contains("TEMP B-TREE"),
            "{plan}"
        );
    }
}

#[test]
fn round_stats_query_uses_the_covering_stats_index_without_a_table_scan() {
    let conn = in_memory_connection().unwrap();
    let plan = plan_text(store::rounds::explain_round_stats(&conn, 3).unwrap());
    assert_eq!(
        plan,
        "SEARCH task_rounds USING COVERING INDEX idx_task_rounds_stats (task_id=?)"
    );
}

#[test]
fn archive_filters_use_their_partial_task_indexes_without_sorts() {
    use protocol::{TaskArchiveFilter, TaskCursor, TaskId, TaskListQuery};
    let conn = in_memory_connection().unwrap();
    let cursor = Some(
        TaskCursor {
            created_at_ms: T0,
            id: TaskId::new("0000000000000001").unwrap(),
        }
        .encode(),
    );
    for (filter, index) in [
        (TaskArchiveFilter::Exclude, "idx_tasks_unarchived_created"),
        (TaskArchiveFilter::Only, "idx_tasks_archived_created"),
    ] {
        let query = TaskListQuery {
            archived: filter,
            limit: Some(25),
            ..Default::default()
        };
        let plan = plan_text(store::reads::explain_task_list(&conn, &query).unwrap());
        assert_eq!(
            plan,
            format!(
                "SCAN t USING INDEX {index}\n\
                 SEARCH c USING INDEX sqlite_autoindex_task_claims_1 (task_id=?) LEFT-JOIN"
            )
        );

        let query = TaskListQuery {
            cursor: cursor.clone(),
            ..query
        };
        let plan = plan_text(store::reads::explain_task_list(&conn, &query).unwrap());
        assert_eq!(
            plan,
            format!(
                "SEARCH t USING INDEX {index} ((created_at_ms,id)<(?,?))\n\
                 SEARCH c USING INDEX sqlite_autoindex_task_claims_1 (task_id=?) LEFT-JOIN"
            )
        );
    }
}

#[test]
fn archive_and_round_stats_indexes_survive_schema_migration() {
    const EXPECTED: [(&str, &str); 3] = [
        (
            "idx_task_rounds_stats",
            "CREATE INDEX idx_task_rounds_stats\n        ON task_rounds(\n            task_id,\n            number,\n            started_at_ms,\n            ended_at_ms,\n            settled_received_at_ms,\n            progress_known_steps,\n            progress_completed_steps,\n            has_usage,\n            usage_input_tokens,\n            usage_output_tokens,\n            usage_cache_read_tokens,\n            usage_cache_write_tokens,\n            usage_reasoning_tokens\n        )",
        ),
        (
            "idx_tasks_unarchived_created",
            "CREATE INDEX idx_tasks_unarchived_created\n        ON tasks(created_at_ms, id)\n        WHERE archived_at_ms IS NULL",
        ),
        (
            "idx_tasks_archived_created",
            "CREATE INDEX idx_tasks_archived_created\n        ON tasks(created_at_ms, id)\n        WHERE archived_at_ms IS NOT NULL",
        ),
    ];
    let fresh = in_memory_connection().unwrap();
    let dir = tempfile::tempdir().unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let db_path = dir.path().join("hub.sqlite");
    drop(store::HubStore::open(&db_path).unwrap());
    {
        let conn = Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "DROP INDEX idx_task_rounds_stats;
             DROP INDEX idx_tasks_unarchived_created;
             DROP INDEX idx_tasks_archived_created;",
        )
        .unwrap();
    }
    drop(store::HubStore::open(&db_path).unwrap());

    let migrated = Connection::open(&db_path).unwrap();
    for (name, expected) in EXPECTED {
        let sql = |conn: &Connection| {
            conn.query_row(
                "SELECT sql FROM sqlite_schema WHERE type = 'index' AND name = ?1",
                [name],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
        };
        assert_eq!(sql(&fresh), expected);
        assert_eq!(sql(&migrated), expected);
    }
}
