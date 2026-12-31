use super::*;

#[test]
fn later_failure_with_lower_id_at_watermark_is_returned_once() {
    let conn = initialized_connection();
    seed(&conn, 0, 3, 1);
    let fail = |index| {
        conn.execute(
            "UPDATE tasks SET status='failed', terminal_at_ms=100 WHERE id=?1",
            [seed_id(0, index).as_str()],
        )
        .unwrap();
    };
    fail(2);
    let baseline = failed_task_watermark(&conn).unwrap();
    fail(1);
    let page = failed_tasks_after(&conn, baseline.as_ref(), 1).unwrap();
    assert_eq!(page[0].id, seed_id(0, 1));
    fail(0);
    let page = failed_tasks_after(&conn, page.last(), 1).unwrap();
    assert_eq!(page[0].id, seed_id(0, 0));
    assert!(failed_tasks_after(&conn, page.last(), 1)
        .unwrap()
        .is_empty());
}

#[test]
fn failed_task_watermark_and_keyset_include_archived_rows_and_ignore_legacy_nulls() {
    let conn = initialized_connection();
    seed(&conn, 0, 4, 1);
    let ids: Vec<TaskId> = (0..4).map(|index| seed_id(0, index)).collect();
    conn.execute_batch(&format!(
        "UPDATE tasks SET status = 'failed', terminal_at_ms = 100, archived_at_ms = 101 WHERE id = '{}';
         UPDATE tasks SET status = 'failed', terminal_at_ms = 100 WHERE id = '{}';
         UPDATE tasks SET status = 'failed', terminal_at_ms = NULL WHERE id = '{}';
         UPDATE tasks SET status = 'cancelled', terminal_at_ms = 999 WHERE id = '{}';",
        ids[0].as_str(),
        ids[1].as_str(),
        ids[2].as_str(),
        ids[3].as_str(),
    ))
    .unwrap();

    let watermark = failed_task_watermark(&conn).unwrap();
    assert_eq!(
        watermark,
        Some(FailedTaskCursor {
            terminal_at_ms: 100,
            id: ids[1].clone(),
            prior_ids: vec![ids[0].clone()],
        }),
        "archived rows count and the ID breaks same-millisecond ties"
    );

    let (first, statements) =
        count_statements(&conn, |conn| failed_tasks_after(conn, None, 1)).unwrap();
    assert_eq!(statements, 1);
    assert_eq!(
        first,
        vec![FailedTaskCursor {
            terminal_at_ms: 100,
            id: ids[0].clone(),
            prior_ids: vec![],
        }]
    );
    assert!(
        failed_tasks_after(&conn, watermark.as_ref(), 10)
            .unwrap()
            .is_empty(),
        "the watermark covers every non-legacy failed row"
    );
    assert_eq!(
        failed_tasks_after(
            &conn,
            Some(&FailedTaskCursor {
                terminal_at_ms: 100,
                id: ids[0].clone(),
                prior_ids: vec![],
            }),
            10,
        )
        .unwrap(),
        vec![FailedTaskCursor {
            terminal_at_ms: 100,
            id: ids[1].clone(),
            prior_ids: vec![ids[0].clone()],
        }],
        "same-millisecond rows resume by ID tie-break and skip the legacy NULL stamp"
    );

    for sql in [FAILED_TASK_WATERMARK_SQL, FAILED_TASKS_AFTER_SQL] {
        let plan = crate::query_plan::explain(&conn, &format!("EXPLAIN QUERY PLAN {sql}")).unwrap();
        assert!(
            plan.iter()
                .any(|step| step.contains("idx_tasks_failed_terminal")),
            "{sql}: {plan:?}"
        );
    }
}

/// A Snapshot issues the same fixed number of statements whatever the Task count is;
/// only crossing a parameter chunk (500 IDs) may add statements.
#[test]
fn snapshot_statement_count_is_independent_of_task_count_within_a_chunk() {
    let conn = initialized_connection();
    seed(&conn, 0, 5, 1);
    let (small, small_count) = count_statements(&conn, |conn| {
        list_snapshot(conn, &HashSet::new(), &Default::default(), 1_000, 1)
    })
    .unwrap();
    assert_eq!(small.tasks.len(), 5);
    seed(&conn, 1, 200, 2);
    let (large, large_count) = count_statements(&conn, |conn| {
        list_snapshot(conn, &HashSet::new(), &Default::default(), 1_000, 1)
    })
    .unwrap();
    assert_eq!(large.tasks.len(), 205);
    assert_eq!(
        small_count, large_count,
        "the statement count is independent of the Task count within one chunk"
    );
    // One count query, one page query, one event-cursor query, one Worker-list query,
    // and one statement per batched derived lookup (deps, blocked, progress, activity,
    // subtree). That is a fixed handful, never proportional to the rows.
    assert!(
        (5..20).contains(&large_count),
        "a Snapshot issues a fixed handful of traced statements, saw small={small_count} large={large_count}"
    );
}

/// A panic inside the traced closure still unregisters the trace callback before the
/// counter is dropped, so the connection can be reused without a dangling callback.
#[test]
fn statement_trace_is_unregistered_when_the_closure_panics() {
    let conn = initialized_connection();
    seed(&conn, 0, 1, 1);

    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = count_statements(&conn, |_conn| -> Result<(), StoreError> {
            panic!("boom");
        });
    }));
    assert!(panicked.is_err(), "the closure panic propagates");

    // The connection is reusable and no trace callback still points at the freed counter:
    // if it did, this statement (and everything after) would dereference freed memory.
    let (_, statements) = count_statements(&conn, |conn| {
        conn.query_row("SELECT COUNT(*) FROM tasks", [], |row| row.get::<_, i64>(0))
            .map_err(StoreError::from)
    })
    .unwrap();
    assert_eq!(statements, 1, "the re-armed trace counts this query");
    let count: i64 = conn
        .query_row("SELECT COUNT(*) FROM tasks", [], |row| row.get(0))
        .unwrap();
    assert_eq!(count, 1, "the connection remains usable after the panic");
}

#[test]
fn diagnostics_load_one_task_and_ignore_monitoring_tables() {
    let conn = initialized_connection();
    seed(&conn, 0, 1, 1);
    let worker = WorkerId::new("0000000000000001").unwrap();
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, approval, inventory_json, created_at_ms) \
        VALUES (?1, 'fixture', 'approved', ?2, 1)",
        params![
            worker.as_str(),
            serde_json::to_string(&inventory(&[])).unwrap()
        ],
    )
    .unwrap();
    let online = HashSet::from([worker]);
    let diagnose =
        |conn: &Connection| crate::eligibility::diagnose(conn, &seed_id(0, 0), &online, 1);
    let (report, reads) = count_statements_containing(
        &conn,
        "FROM tasks t LEFT JOIN task_claims c ON c.task_id = t.id WHERE t.id =",
        diagnose,
    )
    .unwrap();
    assert_eq!(report.diagnostics.online_eligible_worker_count, 1);
    assert_eq!(reads, 1);
    let (_, metric_reads) =
        count_statements_containing(&conn, "worker_metric_samples", diagnose).unwrap();
    assert_eq!(metric_reads, 0);
}

/// Task rows are keyed by column name, so a different physical column order (here `SELECT *`,
/// which also carries the unused `claimed_context_json` column) cannot shift values.
#[test]
fn task_rows_are_read_by_column_name_not_position() {
    let conn = initialized_connection();
    seed(&conn, 0, 1, 1);
    let id = seed_id(0, 0);
    let sql = format!("{} WHERE t.id = ?1", crate::task_row::full_select());
    let row = conn
        .query_row(&sql, [id.as_str()], crate::task_row::task_row)
        .unwrap();
    assert_eq!(row.id, id);
    assert_eq!(row.status, TaskStatus::Queued);
    assert_eq!(row.title, "seeded");
}

/// A stored status outside the canonical set is corrupt internal state, not client input.
#[test]
fn corrupt_task_status_is_an_internal_storage_error() {
    let conn = initialized_connection();
    seed(&conn, 0, 1, 1);
    conn.execute("UPDATE tasks SET status = 'bogus'", [])
        .unwrap();
    let error = crate::task_row::load_task(&conn, &seed_id(0, 0)).unwrap_err();
    assert!(matches!(error, StoreError::Sqlite(_)), "{error:?}");
}

/// A stored identifier outside the canonical format is corrupt internal state, not input.
#[test]
fn corrupt_stored_task_id_is_an_internal_storage_error() {
    let conn = initialized_connection();
    seed(&conn, 0, 1, 1);
    conn.execute(
        "UPDATE tasks SET id = 'not-canonical', root_task_id = 'not-canonical'",
        [],
    )
    .unwrap();
    let error = list_tasks(&conn, &protocol::TaskListQuery::default()).unwrap_err();
    assert!(matches!(error, StoreError::Sqlite(_)), "{error:?}");
}

/// Snapshot/list and related summary projections must not read the full record payload
/// columns; the same row parser still reads every column a full record selects.
#[test]
fn summary_reads_select_only_the_narrow_projection() {
    let conn = initialized_connection();
    seed(&conn, 0, 2, 1);
    let ids = vec![seed_id(0, 0), seed_id(0, 1)];
    for needle in [
        "t.definition_json, t.deliverable_result_markdown",
        "run_json",
        "deliverable_result_markdown",
    ] {
        let (snapshot, count) = count_statements_containing(&conn, needle, |conn| {
            list_snapshot(conn, &HashSet::new(), &Default::default(), 1_000, 1)
        })
        .unwrap();
        assert_eq!(snapshot.tasks.len(), 2);
        assert_eq!(count, 0, "the Snapshot page must not select {needle}");

        let (page, count) = count_statements_containing(&conn, needle, |conn| {
            list_tasks(conn, &TaskListQuery::default())
        })
        .unwrap();
        assert_eq!(page.tasks.len(), 2);
        assert_eq!(count, 0, "the Task List must not select {needle}");

        let (related, count) =
            count_statements_containing(&conn, needle, |conn| related_summaries(conn, &ids))
                .unwrap();
        assert_eq!(related.len(), 2);
        assert_eq!(count, 0, "related summaries must not select {needle}");
    }
    const ROLE_COLUMN: &str = "json_extract(t.definition_json, '$.role') AS role";
    for (label, count, expected) in [
        (
            "Snapshot",
            count_statements_containing(&conn, ROLE_COLUMN, |conn| {
                list_snapshot(conn, &HashSet::new(), &Default::default(), 1_000, 1)
            })
            .unwrap()
            .1,
            1,
        ),
        (
            "Task List",
            count_statements_containing(&conn, ROLE_COLUMN, |conn| {
                list_tasks(conn, &TaskListQuery::default())
            })
            .unwrap()
            .1,
            1,
        ),
        (
            "related summaries",
            count_statements_containing(&conn, ROLE_COLUMN, |conn| related_summaries(conn, &ids))
                .unwrap()
                .1,
            0,
        ),
    ] {
        assert_eq!(
            count, expected,
            "{label} must extract only the role fields its output needs"
        );
    }

    let (record, count) =
        count_statements_containing(&conn, "definition_json", |conn| get_task(conn, &ids[0]))
            .unwrap();
    assert_eq!(count, 1, "a full record still selects its definition");
    let (_, role_count) =
        count_statements_containing(&conn, ROLE_COLUMN, |conn| get_task(conn, &ids[0])).unwrap();
    assert_eq!(
        role_count, 0,
        "a full record decodes role with its definition instead of extracting it twice"
    );
    assert_eq!(record.task.title, "seeded");
}

#[test]
fn json_byte_counter_matches_serialized_bytes() {
    for value in [
        serde_json::json!(null),
        serde_json::json!({"id":"0000000000000001","title":"plain"}),
        serde_json::json!({"escaped":"quote=\" slash=\\ newline=\n unicode=雪"}),
    ] {
        assert_eq!(
            super::super::serialized_len(&value).unwrap(),
            serde_json::to_vec(&value).unwrap().len(),
            "page accounting must count the exact JSON bytes"
        );
    }
}

/// The three wire projections share one derived Task view: common fields, ordering, and
/// status agree across list/snapshot summaries, full records, and related reads.
#[test]
fn snapshot_record_and_related_projections_agree_on_shared_fields() {
    let conn = initialized_connection();
    let tx = conn.unchecked_transaction().unwrap();
    let root = test_id("TP", 0);
    let child = test_id("TP", 1);
    let mut child_definition = definition("child");
    child_definition.parent_task_id = Some(root.clone());
    child_definition.dependencies = vec![protocol::Dependency::finished(root.clone())];
    child_definition.role = Some(RoleName::new("reviewer").unwrap());
    for (id, depth, def) in [
        (&root, 1, definition("root")),
        (&child, 2, child_definition),
    ] {
        seed_held(&tx, id, &root, depth, &def, 1);
    }
    tx.commit().unwrap();

    let page = list_tasks(
        &conn,
        &TaskListQuery {
            limit: Some(10),
            ..Default::default()
        },
    )
    .unwrap();
    let summary = page.tasks.iter().find(|task| task.id == child).unwrap();
    let record = get_task(&conn, &child).unwrap();
    let related = related_summaries(&conn, std::slice::from_ref(&child))
        .unwrap()
        .pop()
        .unwrap();

    assert_eq!(summary.id, record.id);
    assert_eq!(summary.parent_task_id, record.task.parent_task_id);
    assert_eq!(summary.depth, record.depth);
    assert_eq!(summary.title, record.task.title);
    assert_eq!(summary.status, record.status);
    assert_eq!(summary.dependencies, record.task.dependencies);
    assert_eq!(summary.blocked_by, record.blocked_by);
    assert_eq!(summary.role, record.task.role);
    assert_eq!(
        summary.role.as_ref().map(RoleName::as_str),
        Some("reviewer")
    );
    assert_eq!(summary.created_at_ms, record.created_at_ms);
    assert_eq!(summary.updated_at_ms, record.updated_at_ms);

    assert_eq!(related.id, record.id);
    assert_eq!(related.parent_task_id, record.task.parent_task_id);
    assert_eq!(related.depth, record.depth);
    assert_eq!(related.title, record.task.title);
    assert_eq!(related.status, record.status);
    assert_eq!(related.dependencies, record.task.dependencies);
    assert_eq!(related.blocked_by, record.blocked_by);
}
