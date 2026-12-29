//! Unit regressions for the batched Task read models.

use std::collections::HashSet;

use protocol::{
    SpaceId, TaskCursor, TaskId, TaskListQuery, TaskStatus, TaskTreeDirection, WorkerId,
};
use rusqlite::{params, Connection};

use super::queue::queued_keyset_sql;
use super::*;
use crate::schema;

/// Run `fetch` and report how many SQL statements began executing during it.
///
/// Every statement that starts running fires one `SQLITE_TRACE_STMT` event, including
/// re-executions of a cached statement, so the count is the number of store queries issued
/// while the trace was armed. A regression uses this to prove the query count is independent
/// of the number of Tasks on a page.
fn count_statements<T>(
    conn: &Connection,
    fetch: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<(T, usize), StoreError> {
    count_traced_statements(conn, None, fetch)
}

/// Run `fetch` and report how many started statements had `needle` in their SQL text.
///
/// This is a targeted check, not a general instrumentation layer: it proves a specific
/// query is issued or skipped by a projection. A statement whose text SQLite does not
/// expose is not counted.
fn count_statements_containing<T>(
    conn: &Connection,
    needle: &'static str,
    fetch: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<(T, usize), StoreError> {
    count_traced_statements(conn, Some(needle), fetch)
}

/// The one statement-trace registration shared by both counters.
fn count_traced_statements<T>(
    conn: &Connection,
    needle: Option<&'static str>,
    fetch: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<(T, usize), StoreError> {
    use std::ffi::{c_char, c_int, c_uint, c_void, CStr};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rusqlite::ffi;

    struct Ctx {
        needle: Option<&'static str>,
        count: AtomicUsize,
    }

    extern "C" fn tally(
        _event: c_uint,
        ctx: *mut c_void,
        _stmt: *mut c_void,
        sql: *mut c_void,
    ) -> c_int {
        // SAFETY: `ctx` points at the `Ctx` armed below, which outlives the trace.
        let ctx = unsafe { &*(ctx as *const Ctx) };
        match ctx.needle {
            None => {
                ctx.count.fetch_add(1, Ordering::Relaxed);
            }
            Some(needle) => {
                if !sql.is_null() {
                    // SAFETY: `sql` is non-null here and SQLite guarantees it is a
                    // NUL-terminated string valid for the callback's duration.
                    let text = unsafe { CStr::from_ptr(sql as *const c_char) }.to_string_lossy();
                    if text.contains(needle) {
                        ctx.count.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
        c_int::from(0)
    }

    /// Unregisters the trace callback on drop.
    ///
    /// The guard is declared **after** the counter, so a normal return and a panic unwind
    /// both drop it before the counter's storage is freed. That ordering is the whole safety
    /// invariant: the callback closes over a raw pointer to the counter, and SQLite may only
    /// ever hold it for as long as that counter is alive.
    struct TraceGuard {
        handle: *mut ffi::sqlite3,
    }

    impl Drop for TraceGuard {
        fn drop(&mut self) {
            // SAFETY: `handle` is the live connection this guard was armed on and is still
            // open (the caller holds `conn`). Clearing the trace with `0`/`None` cannot call
            // the callback, so it is safe during unwinding too.
            unsafe { ffi::sqlite3_trace_v2(self.handle, 0, None, std::ptr::null_mut()) };
        }
    }

    let ctx = Box::new(Ctx {
        needle,
        count: AtomicUsize::new(0),
    });
    let raw = (&*ctx as *const Ctx).cast_mut().cast::<c_void>();
    // SAFETY: `conn.handle()` is a live connection for the call's duration; the trace
    // callback has the signature `sqlite3_trace_v2` expects, and `ctx` stays alive because
    // the guard below drops (unregisters) before `ctx`.
    let handle = unsafe { conn.handle() };
    // SAFETY: registering a trace hook on the live handle with a matching lifetime.
    let armed = unsafe { ffi::sqlite3_trace_v2(handle, ffi::SQLITE_TRACE_STMT, Some(tally), raw) };
    if armed != ffi::SQLITE_OK {
        return Err(StoreError::internal("could not arm the statement trace"));
    }
    let _guard = TraceGuard { handle };
    let result = fetch(conn);
    Ok((result?, ctx.count.load(Ordering::Relaxed)))
}

fn test_id(prefix: &str, index: usize) -> TaskId {
    let width = 16 - prefix.len();
    TaskId::new(format!("{prefix}{index:0width$}")).unwrap()
}

fn seed_id(prefix: usize, index: usize) -> TaskId {
    test_id(&format!("S{prefix:02}"), index)
}

fn definition(title: &str) -> protocol::TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "p" })).unwrap()
}

fn initialized_connection() -> Connection {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
    conn
}

fn seed_held(
    tx: &rusqlite::Transaction<'_>,
    id: &TaskId,
    root_task_id: &TaskId,
    depth: u8,
    definition: &protocol::TaskDefinition,
    now_ms: i64,
) {
    crate::tasks::insert_task(
        tx,
        &crate::tasks::NewTask {
            id,
            root_task_id,
            depth,
            owner_worker_id: None,
            created_by_worker_id: None,
        },
        definition,
        now_ms,
    )
    .unwrap();
}

fn seed(conn: &Connection, prefix: usize, count: usize, now_ms: i64) {
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..count {
        let id = seed_id(prefix, index);
        let definition = definition("seeded");
        seed_held(&tx, &id, &id, 1, &definition, now_ms);
        let row = crate::task_row::load_task(&tx, &id).unwrap();
        crate::tasks::transition_task(&tx, &row, TaskStatus::Queued, now_ms).unwrap();
    }
    tx.commit().unwrap();
}

#[test]
fn failed_task_ids_includes_archived_rows_across_pages_in_one_indexed_read() {
    let conn = initialized_connection();
    let count = protocol::MAX_TASK_LIST_LIMIT + 1;
    seed(&conn, 0, count, 1);
    conn.execute("UPDATE tasks SET status = 'failed'", [])
        .unwrap();
    conn.execute(
        "UPDATE tasks SET archived_at_ms = 2 WHERE id = ?1",
        [seed_id(0, 0).as_str()],
    )
    .unwrap();
    seed(&conn, 1, 1, 3);

    let (ids, statements) = count_statements(&conn, failed_task_ids).unwrap();
    assert_eq!(statements, 1);
    assert_eq!(ids, (0..count).map(|i| seed_id(0, i)).collect());
    let plan =
        crate::query_plan::explain(&conn, &format!("EXPLAIN QUERY PLAN {FAILED_TASK_IDS_SQL}"))
            .unwrap();
    assert!(
        plan.iter()
            .any(|step| step.contains("SEARCH tasks") && step.contains("status=?")),
        "{plan:?}"
    );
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

/// The wakeup scan pages through every queued Task exactly once in claim order, even when
/// all Tasks share one `created_at_ms`, and reports the end of the queue.
#[test]
fn queued_scan_pages_every_task_once_in_keyset_order() {
    let conn = initialized_connection();
    // 205 Tasks at the same timestamp exercise the `id` tie-break of the keyset cursor.
    seed(&conn, 0, 205, 1);

    let mut seen = Vec::new();
    let mut cursor: Option<QueuedCursor> = None;
    loop {
        let page = list_queued_tasks(&conn, cursor.as_ref(), 100).unwrap();
        seen.extend(page.tasks.iter().map(|(id, _)| id.to_string()));
        assert!(seen.len() <= 205, "the cursor must advance");
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }

    assert_eq!(seen.len(), 205, "every queued Task is scanned once");
    let mut unique = seen.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), 205, "no Task is scanned twice");
    let mut sorted = seen.clone();
    sorted.sort_unstable();
    assert_eq!(seen, sorted, "the scan preserves keyset order");
}

/// Insert one queued Task with an explicit priority and arrival instant.
fn seed_prioritized(
    conn: &Connection,
    id: &TaskId,
    priority: protocol::TaskPriority,
    created_at_ms: i64,
) {
    let mut def = definition("prioritized");
    def.priority = priority;
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, id, id, 1, &def, created_at_ms);
    let row = crate::task_row::load_task(&tx, id).unwrap();
    crate::tasks::transition_task(&tx, &row, TaskStatus::Queued, created_at_ms).unwrap();
    tx.commit().unwrap();
}

/// Queued Tasks scan and claim in `priority DESC, created_at_ms ASC, id ASC` order: high
/// before normal before low, FIFO within one priority, and a `held` high Task with an
/// unsatisfied dependency never appears.
#[test]
fn queued_scan_orders_priority_descending_then_fifo_and_skips_held() {
    use protocol::TaskPriority;
    let conn = initialized_connection();
    let low = test_id("C", 0);
    let normal_old = test_id("N", 0);
    let normal_new = test_id("N", 1);
    let high_old = test_id("H", 0);
    let high_new = test_id("H", 1);
    seed_prioritized(&conn, &low, TaskPriority::Low, 1);
    seed_prioritized(&conn, &normal_old, TaskPriority::Normal, 2);
    seed_prioritized(&conn, &high_old, TaskPriority::High, 3);
    seed_prioritized(&conn, &normal_new, TaskPriority::Normal, 4);
    seed_prioritized(&conn, &high_new, TaskPriority::High, 5);

    // A held high-priority Task whose dependency is not finished stays out of the scan.
    let blocked = test_id("B", 0);
    let mut blocked_def = definition("blocked");
    blocked_def.priority = TaskPriority::High;
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, &blocked, &blocked, 1, &blocked_def, 0);
    crate::tasks::insert_task_dependencies(
        &tx,
        &blocked,
        &[protocol::Dependency::finished(low.clone())],
    )
    .unwrap();
    tx.commit().unwrap();

    let expected = vec![
        high_old.clone(),
        high_new.clone(),
        normal_old.clone(),
        normal_new.clone(),
        low.clone(),
    ];
    assert_eq!(
        list_queued_tasks(&conn, None, 100)
            .unwrap()
            .tasks
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>(),
        expected
    );
    // Paging with a bounded page preserves the same order across pages.
    let mut paged = Vec::new();
    let mut cursor: Option<QueuedCursor> = None;
    loop {
        let page = list_queued_tasks(&conn, cursor.as_ref(), 2).unwrap();
        paged.extend(page.tasks.iter().map(|(id, _)| id.clone()));
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(paged, expected);

    let worker = WorkerId::new("0000000000000001").unwrap();
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
         VALUES (?1, 'x', 0, 'approved', 'worker', 0)",
        [worker.as_str()],
    )
    .unwrap();
    assert_eq!(
        claimable_for_worker(&conn, &worker, Some(&inventory(&[])), 100).unwrap(),
        expected
    );
}

fn inventory(capabilities: &[&str]) -> protocol::WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": capabilities,
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap()
}

/// A corrupt stored Task definition is an error from the claimable scan, never a silently
/// skipped Task that could hide an older eligible one.
#[test]
fn claimable_scan_propagates_a_corrupt_definition() {
    let conn = initialized_connection();
    seed(&conn, 0, 1, 1);
    conn.execute("UPDATE tasks SET definition_json = 'not json'", [])
        .unwrap();
    let worker = protocol::WorkerId::new("0000000000000000").unwrap();
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
         VALUES (?1, 'x', 0, 'approved', 'worker', 0)",
        [worker.as_str()],
    )
    .unwrap();
    let result = claimable_for_worker(&conn, &worker, Some(&inventory(&[])), 10);
    assert!(
        matches!(result, Err(StoreError::Json(_))),
        "a corrupt definition propagates instead of being skipped: {result:?}"
    );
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

/// Detail and summary projections must both use the same authoritative edges.
#[test]
fn records_batch_dependency_edges_across_chunk_boundaries() {
    use protocol::TaskTreeDirection;

    let conn = initialized_connection();
    let tx = conn.unchecked_transaction().unwrap();

    let root = test_id("TREE", 0);
    let root_def = definition("root");
    seed_held(&tx, &root, &root, 1, &root_def, 1);

    // One unfinished sibling dependency, so every child's `blockedBy` is non-empty.
    let dep = test_id("DEP", 0);
    let dep_def: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "dep",
        "prompt": "p",
        "parentTaskId": root.as_str(),
    }))
    .unwrap();
    seed_held(&tx, &dep, &root, 2, &dep_def, 1);
    crate::tasks::transition_task(
        &tx,
        &crate::task_row::load_task(&tx, &dep).unwrap(),
        TaskStatus::Queued,
        1,
    )
    .unwrap();

    // 600 children under the root: with the dependency and root the tree is 602 rows, two
    // 500-ID chunks.
    for index in 0..600 {
        let id = test_id("CHDR", index);
        let def: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
            "title": "child",
            "prompt": "p",
            "parentTaskId": root.as_str(),
            "dependencies": [{ "taskId": dep.as_str() }],
        }))
        .unwrap();
        seed_held(&tx, &id, &root, 2, &def, 1);
    }
    tx.commit().unwrap();

    // The Record tree fetches one edge set per batch of full records.
    let (tree, dep_queries) =
        count_statements_containing(&conn, "FROM task_dependencies", |conn| {
            get_task_tree(conn, &root, TaskTreeDirection::Descendants, 3, 1_000)
        })
        .unwrap();
    assert_eq!(
        dep_queries,
        tree.tasks.len().div_ceil(RECORD_BATCH),
        "one edge query per chunk"
    );
    assert_eq!(tree.tasks.len(), 602, "the tree crosses the 500-ID chunk");
    let first_chunk = tree
        .tasks
        .iter()
        .find(|task| task.id == test_id("CHDR", 0))
        .expect("child record");
    let second_chunk = tree
        .tasks
        .iter()
        .enumerate()
        .find(|(index, task)| *index >= 500 && task.id.as_str().starts_with("CHDR"))
        .map(|(_index, task)| task)
        .expect("a child record in the second 500-ID chunk");
    for child in [first_chunk, second_chunk] {
        assert_eq!(
            child.task.dependencies,
            vec![protocol::Dependency::finished(dep.clone())]
        );
        assert_eq!(child.blocked_by.len(), 1);
        assert_eq!(child.blocked_by[0].task_id, dep);
        assert_eq!(child.blocked_by[0].status, TaskStatus::Queued);
    }

    let (record, dep_queries) =
        count_statements_containing(&conn, "FROM task_dependencies", |conn| {
            get_task(conn, &test_id("CHDR", 0))
        })
        .unwrap();
    assert_eq!(dep_queries, 1, "one edge query for one record");
    assert_eq!(
        record.task.dependencies,
        vec![protocol::Dependency::finished(dep.clone())]
    );
    assert_eq!(record.blocked_by.len(), 1);
    assert_eq!(record.blocked_by[0].task_id, dep);

    // The Summary projection still loads declared dependencies (one statement per chunk)
    // and keeps both dependencies and blockedBy correct on each chunk.
    let (snapshot, dep_queries) =
        count_statements_containing(&conn, "FROM task_dependencies", |conn| {
            list_snapshot(conn, &HashSet::new(), &Default::default(), 1_000, 1)
        })
        .unwrap();
    assert_eq!(
        dep_queries, 2,
        "summaries load dependencies exactly once per 500-ID chunk"
    );
    let summary = snapshot
        .tasks
        .iter()
        .find(|task| task.id == test_id("CHDR", 0))
        .expect("child summary");
    let second_summary = snapshot
        .tasks
        .iter()
        .enumerate()
        .find(|(index, task)| *index >= 500 && task.id.as_str().starts_with("CHDR"))
        .map(|(_index, task)| task)
        .expect("a child summary in the second 500-ID chunk");
    for child in [summary, second_summary] {
        assert_eq!(
            child.dependencies,
            vec![protocol::Dependency::finished(dep.clone())]
        );
        assert_eq!(child.blocked_by.len(), 1);
        assert_eq!(child.blocked_by[0].task_id, dep);
    }
}

/// The one-hop related read costs a fixed number of statements for up to a full parameter
/// chunk of relatives, and only crossing `PARAM_CHUNK` adds statements.
///
/// This is the measured counterpart of the PR's structural claim: it pins the query count
/// itself, so a future projection that regresses to one statement per relative fails here.
#[test]
fn related_summary_statement_count_is_fixed_within_a_chunk() {
    let conn = initialized_connection();

    // A parent with N children; each child also declares the parent as a dependency, so both
    // the dependency and blocked-dependency projections have real rows to bind.
    let parent = test_id("PRNT", 0);
    let parent_def = definition("parent");
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, &parent, &parent, 1, &parent_def, 1);
    tx.commit().unwrap();

    let add_children = |range: std::ops::Range<usize>| {
        let tx = conn.unchecked_transaction().unwrap();
        for index in range {
            let id = test_id("KD", index);
            let def: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
                "title": "child",
                "prompt": "p",
                "parentTaskId": parent.as_str(),
                "dependencies": [{ "taskId": parent.as_str() }],
            }))
            .unwrap();
            seed_held(&tx, &id, &parent, 2, &def, 1);
        }
        tx.commit().unwrap();
    };

    add_children(0..10);
    let ids: Vec<TaskId> = (0..10).map(|index| test_id("KD", index)).collect();
    let (small, small_count) =
        count_statements(&conn, |conn| related_summaries(conn, &ids)).unwrap();
    assert_eq!(small.len(), 10);
    assert!(small.iter().all(|summary| summary.blocked_by.len() == 1));
    // Measured: one row statement plus one batched dependency-edge statement (declared and
    // blocking dependencies share one query per chunk).
    assert_eq!(
        small_count, 2,
        "ten relatives cost two statements, saw {small_count}"
    );

    // Ten times as many relatives stay on the same statement count: the batched read is one
    // row statement plus one per derived lookup, not one per Task.
    add_children(10..100);
    let ids: Vec<TaskId> = (0..100).map(|index| test_id("KD", index)).collect();
    let (large, large_count) =
        count_statements(&conn, |conn| related_summaries(conn, &ids)).unwrap();
    assert_eq!(large.len(), 100);
    assert_eq!(
        small_count, large_count,
        "the related read is not proportional to the Task count within one parameter chunk"
    );

    // A full bounded page's worth of relatives keeps that same fixed count.
    let full: Vec<TaskId> = (0..crate::reads::PARAM_CHUNK)
        .map(|index| test_id("PG", index))
        .collect();
    let tx = conn.unchecked_transaction().unwrap();
    for id in &full {
        let def = definition("page child");
        seed_held(&tx, id, id, 1, &def, 0);
    }
    tx.commit().unwrap();
    let (page, page_count) =
        count_statements(&conn, |conn| related_summaries(conn, &full)).unwrap();
    assert_eq!(page.len(), crate::reads::PARAM_CHUNK);
    assert_eq!(
        small_count,
        page_count,
        "a full {} -Task page stays at {small_count} statements, saw {page_count}",
        crate::reads::PARAM_CHUNK
    );
    // Beyond one chunk the fixed lookups repeat per chunk, so the growth is linear in
    // chunks, never in Tasks.
    let beyond: Vec<TaskId> = (0..crate::reads::PARAM_CHUNK + 1)
        .map(|index| test_id("PG", index))
        .collect();
    let tx = conn.unchecked_transaction().unwrap();
    for id in beyond.iter().skip(crate::reads::PARAM_CHUNK) {
        let def = definition("overflow child");
        seed_held(&tx, id, id, 1, &def, 0);
    }
    tx.commit().unwrap();
    let (overflow, overflow_count) =
        count_statements(&conn, |conn| related_summaries(conn, &beyond)).unwrap();
    assert_eq!(overflow.len(), crate::reads::PARAM_CHUNK + 1);
    assert!(
        overflow_count > page_count && overflow_count <= page_count * 2,
        "the second chunk repeats the fixed lookups only once: {page_count} -> {overflow_count}"
    );
}

/// Snapshot/list and related summary projections must not read the full record payload
/// columns; the same row parser still reads every column a full record selects.
#[test]
fn summary_reads_select_only_the_narrow_projection() {
    let conn = initialized_connection();
    seed(&conn, 0, 2, 1);
    let ids = vec![seed_id(0, 0), seed_id(0, 1)];
    for needle in ["definition_json", "run_json", "deliverable_result_markdown"] {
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

    let (record, count) =
        count_statements_containing(&conn, "definition_json", |conn| get_task(conn, &ids[0]))
            .unwrap();
    assert_eq!(count, 1, "a full record still selects its definition");
    assert_eq!(record.task.title, "seeded");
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

#[test]
fn large_task_pages_resume_at_the_last_delivered_summary_and_clip_the_tree() {
    let conn = initialized_connection();
    let tx = conn.unchecked_transaction().unwrap();
    let root = TaskId::new("0000000000000000").unwrap();
    let mut def = definition(&"树".repeat(256));
    let mut expected = Vec::new();
    for index in 0..1800 {
        let id = TaskId::new(format!("{index:016}")).unwrap();
        def.parent_task_id = (index > 0).then(|| root.clone());
        def.prompt = if index < 40 {
            "p".repeat(64 * 1024)
        } else {
            "p".into()
        };
        seed_held(&tx, &id, &root, if index == 0 { 1 } else { 2 }, &def, 0);
        expected.push(id);
    }
    tx.commit().unwrap();
    let tree = get_task_tree(&conn, &root, TaskTreeDirection::Descendants, 3, 500).unwrap();
    assert!(tree.truncated && (1..40).contains(&tree.tasks.len()));
    assert!(serde_json::to_vec(&tree.tasks).unwrap().len() <= 2 * 1024 * 1024);
    let mut query = TaskListQuery {
        limit: Some(2000),
        ..Default::default()
    };
    let mut seen = Vec::new();
    loop {
        let page = list_tasks(&conn, &query).unwrap();
        assert!(!page.tasks.is_empty());
        assert!(serde_json::to_vec(&page.tasks).unwrap().len() <= 2 * 1024 * 1024);
        if seen.is_empty() {
            assert!(page.truncated);
        }
        seen.extend(page.tasks.into_iter().map(|task| task.id));
        assert!(seen.len() <= expected.len());
        if !page.truncated {
            break;
        }
        query.cursor = Some(page.next_cursor.unwrap());
    }
    expected.reverse();
    assert_eq!(seen, expected);
}

#[test]
fn claim_scan_statement_count_does_not_grow_with_distinct_spaces() {
    let conn = initialized_connection();
    let worker = WorkerId::new("0000000000000001").unwrap();
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, approval, created_at_ms)
         VALUES (?1, 'x', 'approved', 0)",
        [worker.as_str()],
    )
    .unwrap();
    seed(&conn, 0, 128, 1);
    let scan = || {
        count_statements(&conn, |db| {
            claimable_for_worker(db, &worker, Some(&inventory(&[])), 200)
        })
        .unwrap()
    };
    let (general, baseline) = scan();
    assert_eq!(general.len(), 128);
    assert_eq!(baseline, 2, "one trust lookup and one queue statement");
    conn.execute_batch(
        "INSERT INTO spaces SELECT id, title, 1, 1 FROM tasks;
         UPDATE tasks SET space_id=id;
         INSERT INTO space_worker_grants
         SELECT id, '0000000000000001', CASE WHEN rowid%2=0 THEN 'collaborate' ELSE 'read' END, 1, 1
         FROM tasks WHERE rowid<=100;",
    )
    .unwrap();
    let (granted, statements) = scan();
    let expected: Vec<_> = general
        .iter()
        .take(100)
        .skip(1)
        .step_by(2)
        .cloned()
        .collect();
    assert_eq!(granted, expected);
    assert_eq!(
        statements, baseline,
        "one batch, independent of Space count"
    );
    conn.execute("UPDATE workers SET revoked=1", []).unwrap();
    assert!(scan().0.is_empty());
}

#[test]
fn queued_pages_seek_past_the_cursor_and_into_lower_priorities() {
    let conn = initialized_connection();
    for with_grant in [false, true] {
        let plan = crate::query_plan::explain(
            &conn,
            &format!("EXPLAIN QUERY PLAN {}", queued_keyset_sql(with_grant)),
        )
        .unwrap()
        .join("\n");
        assert!(
            plan.contains("priority=? AND (created_at_ms,id)>"),
            "{plan}"
        );
        assert!(plan.contains("priority<?"), "{plan}");
        assert!(!plan.contains("TEMP B-TREE"), "{plan}");
    }
}

#[test]
fn claim_scan_uses_priority_order_and_looks_up_each_grant_by_key() {
    let conn = initialized_connection();
    let plan = crate::query_plan::explain(
        &conn,
        &format!("EXPLAIN QUERY PLAN {}", queued_keyset_sql(true)),
    )
    .unwrap()
    .join("\n");
    assert!(
        plan.contains("SEARCH tasks USING INDEX idx_tasks_queued_order"),
        "{plan}"
    );
    assert!(
        plan.contains("SEARCH g USING INDEX")
            && plan.contains("worker_id=?")
            && plan.contains("space_id=?"),
        "{plan}"
    );
    assert!(!plan.contains("TEMP B-TREE"), "{plan}");
}

fn insert_worker(conn: &Connection, worker: &WorkerId, approval: &str, revoked: i64) {
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
         VALUES (?1, 'x', ?2, ?3, 'worker', 0)",
        params![worker.as_str(), revoked, approval],
    )
    .unwrap();
}

#[test]
fn batched_relation_queries_use_primary_key_indexes_without_sorting() {
    let conn = initialized_connection();

    let edges = super::batch::explain_dependency_edges(&conn)
        .unwrap()
        .join("\n");
    assert!(edges.contains("SEARCH d USING INDEX"), "{edges}");
    assert!(edges.contains("task_dependencies"), "{edges}");
    assert!(edges.contains("SEARCH t USING INDEX"), "{edges}");
    assert!(edges.contains("SEARCH r USING INDEX"), "{edges}");
    assert!(!edges.contains("TEMP B-TREE"), "{edges}");

    let subtree = super::batch::explain_subtree_counts(&conn)
        .unwrap()
        .join("\n");
    assert!(subtree.contains("SEARCH tasks USING"), "{subtree}");
    assert!(
        subtree.contains("SEARCH t USING INDEX idx_tasks_parent (parent_task_id=?)"),
        "{subtree}"
    );
    assert!(!subtree.contains("SCAN CONSTANT ROW"), "{subtree}");
    assert!(!subtree.contains("SCAN tasks"), "{subtree}");

    let activity = super::batch::explain_activity_counts(&conn)
        .unwrap()
        .join("\n");
    assert!(
        activity.contains("SEARCH task_activity USING COVERING INDEX"),
        "{activity}"
    );
    assert!(activity.contains("(task_id=?)"), "{activity}");

    let artifacts = super::batch::explain_artifacts(&conn).unwrap().join("\n");
    assert!(
        artifacts.contains("SEARCH task_artifacts USING INDEX"),
        "{artifacts}"
    );
    assert!(artifacts.contains("(task_id=?)"), "{artifacts}");
    assert!(!artifacts.contains("TEMP B-TREE"), "{artifacts}");

    let links = super::batch::explain_links(&conn).unwrap().join("\n");
    assert!(links.contains("SEARCH task_links USING INDEX"), "{links}");
    assert!(links.contains("(task_id=?)"), "{links}");
    assert!(!links.contains("TEMP B-TREE"), "{links}");

    let positions = super::queue::explain_queued_positions(&conn)
        .unwrap()
        .join("\n");
    assert!(
        positions.contains("SEARCH tasks USING INDEX"),
        "{positions}"
    );
    assert!(positions.contains("(id=?)"), "{positions}");
    assert!(!positions.contains("TEMP B-TREE"), "{positions}");
}

#[test]
fn filtered_task_list_plans_seek_indexes_with_a_deterministic_cursor_order() {
    let conn = initialized_connection();
    let plan = |query: &TaskListQuery| explain_task_list(&conn, query).unwrap().join("\n");

    let plan_text = plan(&TaskListQuery::default());
    assert!(plan_text.contains("idx_tasks_created"), "{plan_text}");
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let cursor = TaskCursor {
        created_at_ms: 10,
        id: test_id("CR", 0),
    }
    .encode();
    let plan_text = plan(&TaskListQuery {
        cursor: Some(cursor),
        ..Default::default()
    });
    assert!(plan_text.contains("(created_at_ms,id)<"), "{plan_text}");
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let plan_text = plan(&TaskListQuery {
        space_id: Some(SpaceId::new("general")),
        ..Default::default()
    });
    assert!(
        plan_text.contains("SEARCH t USING INDEX idx_tasks_space_created"),
        "{plan_text}"
    );
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let plan_text = plan(&TaskListQuery {
        status: Some(TaskStatus::Finished),
        ..Default::default()
    });
    assert!(
        plan_text.contains("SEARCH t USING INDEX idx_tasks_status_created_id"),
        "{plan_text}"
    );
    assert!(!plan_text.contains("TEMP B-TREE"), "{plan_text}");

    let plan_text = plan(&TaskListQuery {
        parent_task_id: Some(test_id("PAR", 0)),
        ..Default::default()
    });
    assert!(plan_text.contains("idx_tasks_parent"), "{plan_text}");

    let owner = WorkerId::new("0000000000000001").unwrap();
    let plan_text = plan(&TaskListQuery {
        owner_worker_id: Some(owner.clone()),
        ..Default::default()
    });
    assert!(plan_text.contains("idx_tasks_owner"), "{plan_text}");

    let count = super::list::explain_task_count(
        &conn,
        &TaskListQuery {
            status: Some(TaskStatus::Finished),
            ..Default::default()
        },
    )
    .unwrap()
    .join("\n");
    assert!(
        count.contains("USING COVERING INDEX idx_tasks_status_created_id"),
        "{count}"
    );
    assert!(!count.contains("TEMP B-TREE"), "{count}");

    insert_worker(&conn, &owner, "approved", 0);
    let scoped =
        super::list::explain_task_list_for_worker(&conn, &TaskListQuery::default(), &owner)
            .unwrap()
            .join("\n");
    assert!(scoped.contains("idx_tasks_created"), "{scoped}");
    assert!(scoped.contains("space_worker_grants"), "{scoped}");
    assert!(!scoped.contains("TEMP B-TREE"), "{scoped}");
}

#[test]
fn task_list_cursor_breaks_equal_timestamp_ties_by_id_without_skipping_or_repeating() {
    let conn = initialized_connection();
    seed(&conn, 0, 25, 1);

    let mut query = TaskListQuery {
        limit: Some(7),
        ..Default::default()
    };
    let mut seen = Vec::new();
    let mut pages = 0;
    loop {
        let page = list_tasks(&conn, &query).unwrap();
        assert_eq!(page.total_tasks, 25);
        assert_eq!(page.next_cursor.is_some(), page.truncated);
        seen.extend(page.tasks.iter().map(|task| task.id.clone()));
        pages += 1;
        assert!(pages <= 5, "pagination must advance");
        if !page.truncated {
            break;
        }
        query.cursor = page.next_cursor;
    }
    let mut expected: Vec<TaskId> = (0..25).map(|index| seed_id(0, index)).collect();
    expected.reverse();
    assert_eq!(seen, expected, "ties break by descending Task ID");
    assert_eq!(pages, 4);

    // A cursor between two tied rows resumes strictly after it.
    let page = list_tasks(
        &conn,
        &TaskListQuery {
            limit: Some(100),
            cursor: Some(
                TaskCursor {
                    created_at_ms: 1,
                    id: seed_id(0, 10),
                }
                .encode(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(page.total_tasks, 25);
    let ids: Vec<TaskId> = page.tasks.iter().map(|task| task.id.clone()).collect();
    assert_eq!(
        ids,
        (0..10)
            .rev()
            .map(|index| seed_id(0, index))
            .collect::<Vec<_>>()
    );
    assert!(!page.truncated);
    assert_eq!(page.next_cursor, None);

    // Past the final row the page is empty and still reports the unfiltered total.
    let page = list_tasks(
        &conn,
        &TaskListQuery {
            limit: Some(7),
            cursor: Some(
                TaskCursor {
                    created_at_ms: 1,
                    id: seed_id(0, 0),
                }
                .encode(),
            ),
            ..Default::default()
        },
    )
    .unwrap();
    assert!(page.tasks.is_empty());
    assert_eq!(page.total_tasks, 25);
    assert!(!page.truncated);
    assert_eq!(page.next_cursor, None);
}

#[test]
fn worker_task_list_uses_its_read_boundary_and_looks_up_its_worker_once() {
    let conn = initialized_connection();
    conn.execute_batch(
        "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
         VALUES ('alpha', 'Alpha', 0, 0), ('beta', 'Beta', 0, 0);",
    )
    .unwrap();
    let worker = WorkerId::new("0000000000000001").unwrap();
    insert_worker(&conn, &worker, "approved", 0);
    conn.execute(
        "INSERT INTO space_worker_grants \
         (space_id, worker_id, access_level, created_at_ms, updated_at_ms) \
         VALUES ('alpha', ?1, 'read', 0, 0)",
        params![worker.as_str()],
    )
    .unwrap();
    let general = test_id("GEN", 0);
    let alpha = test_id("APP", 0);
    let beta = test_id("BET", 0);
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, &general, &general, 1, &definition("general"), 1);
    let alpha_definition = protocol::TaskDefinition {
        space_id: SpaceId::new("alpha"),
        ..definition("alpha")
    };
    seed_held(&tx, &alpha, &alpha, 1, &alpha_definition, 2);
    let beta_definition = protocol::TaskDefinition {
        space_id: SpaceId::new("beta"),
        ..definition("beta")
    };
    seed_held(&tx, &beta, &beta, 1, &beta_definition, 3);
    tx.commit().unwrap();

    let query = TaskListQuery {
        limit: Some(10),
        ..Default::default()
    };
    let (page, worker_reads) =
        count_statements_containing(&conn, "FROM workers WHERE worker_id = ?1", |conn| {
            list_tasks_for_worker(conn, &query, Some(&worker))
        })
        .unwrap();
    assert_eq!(
        worker_reads, 1,
        "the count and page statements share one Worker approval lookup"
    );
    assert_eq!(page.total_tasks, 2);
    let ids: Vec<TaskId> = page.tasks.iter().map(|task| task.id.clone()).collect();
    assert_eq!(ids, vec![alpha.clone(), general.clone()]);
    assert!(!page.truncated);
    assert_eq!(page.next_cursor, None);

    // The cursor extends the page bindings after both user and Worker filters.
    let mut query = TaskListQuery {
        status: Some(TaskStatus::Held),
        limit: Some(1),
        ..Default::default()
    };
    let first = list_tasks_for_worker(&conn, &query, Some(&worker)).unwrap();
    assert_eq!(first.tasks[0].id, alpha);
    query.cursor = first.next_cursor;
    let second = list_tasks_for_worker(&conn, &query, Some(&worker)).unwrap();
    assert_eq!(second.total_tasks, 2);
    assert_eq!(second.tasks[0].id, general);
    assert!(!second.truncated);

    // A Space outside the Worker's grants stays hidden even when named explicitly.
    let query = TaskListQuery {
        space_id: Some(SpaceId::new("beta")),
        limit: Some(10),
        ..Default::default()
    };
    let page = list_tasks_for_worker(&conn, &query, Some(&worker)).unwrap();
    assert_eq!(page.total_tasks, 0);
    assert!(page.tasks.is_empty());

    // Revocation removes both the implicit general grant and explicit grants.
    conn.execute("UPDATE workers SET revoked = 1", []).unwrap();
    let query = TaskListQuery {
        limit: Some(10),
        ..Default::default()
    };
    let page = list_tasks_for_worker(&conn, &query, Some(&worker)).unwrap();
    assert_eq!(page.total_tasks, 0);
    assert!(page.tasks.is_empty());
}

#[test]
fn dependency_edges_order_declared_and_blocking_views_by_dependency_id() {
    use protocol::DependencyCondition;

    let conn = initialized_connection();
    let dependent = test_id("EDGE", 40);
    let finished = test_id("EDGE", 10);
    let idle_settled = test_id("EDGE", 20);
    let closed_only = test_id("EDGE", 25);
    let running = test_id("EDGE", 30);
    let tx = conn.unchecked_transaction().unwrap();
    for id in [&finished, &idle_settled, &closed_only, &running] {
        seed_held(&tx, id, id, 1, &definition("prerequisite"), 1);
    }
    seed_held(&tx, &dependent, &dependent, 1, &definition("dependent"), 1);
    for (id, status) in [
        (&finished, "finished"),
        (&idle_settled, "running"),
        (&closed_only, "running"),
        (&running, "running"),
    ] {
        tx.execute(
            "UPDATE tasks SET status = ?1 WHERE id = ?2",
            params![status, id.as_str()],
        )
        .unwrap();
    }
    tx.execute(
        "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason) \
         VALUES (?1, 1, 1, 2, 'idle')",
        params![idle_settled.as_str()],
    )
    .unwrap();
    tx.execute(
        "INSERT INTO task_rounds (task_id, number, started_at_ms, ended_at_ms, reason) \
         VALUES (?1, 1, 1, 2, 'closed')",
        params![closed_only.as_str()],
    )
    .unwrap();
    // Edges are inserted out of dependency-ID order on purpose.
    for (dependency, condition) in [
        (&running, "finished"),
        (&closed_only, "idle"),
        (&finished, "idle"),
        (&idle_settled, "idle"),
    ] {
        tx.execute(
            "INSERT INTO task_dependencies (task_id, depends_on_task_id, condition) \
             VALUES (?1, ?2, ?3)",
            params![dependent.as_str(), dependency.as_str(), condition],
        )
        .unwrap();
    }
    tx.commit().unwrap();

    let declared = super::dependencies(&conn, &dependent).unwrap();
    let declared_ids: Vec<TaskId> = declared
        .iter()
        .map(|dependency| dependency.task_id.clone())
        .collect();
    assert_eq!(
        declared_ids,
        vec![
            finished.clone(),
            idle_settled.clone(),
            closed_only.clone(),
            running.clone()
        ]
    );
    let conditions: Vec<DependencyCondition> = declared
        .iter()
        .map(|dependency| dependency.condition)
        .collect();
    assert_eq!(
        conditions,
        vec![
            DependencyCondition::Idle,
            DependencyCondition::Idle,
            DependencyCondition::Idle,
            DependencyCondition::Finished
        ]
    );

    let blocked = super::blocked_dependencies(&conn, &dependent).unwrap();
    let blocked_ids: Vec<TaskId> = blocked
        .iter()
        .map(|dependency| dependency.task_id.clone())
        .collect();
    assert_eq!(blocked_ids, vec![closed_only.clone(), running.clone()]);
    assert_eq!(blocked[0].condition, DependencyCondition::Idle);
    assert_eq!(blocked[0].status, TaskStatus::Running);
    assert_eq!(blocked[1].condition, DependencyCondition::Finished);

    let summary = list_snapshot(&conn, &HashSet::new(), &Default::default(), 100, 1)
        .unwrap()
        .tasks
        .into_iter()
        .find(|task| task.id == dependent)
        .unwrap();
    assert_eq!(summary.dependencies, declared);
    assert_eq!(summary.blocked_by, blocked);
}

#[test]
fn batched_row_loader_preserves_caller_order_and_reports_missing_ids() {
    let conn = initialized_connection();
    seed(&conn, 0, 3, 1);
    let ids = vec![seed_id(0, 2), seed_id(0, 0), seed_id(0, 1)];
    let rows =
        super::batch::load_rows_by_ids(&conn, &ids, super::batch::Projection::Summary).unwrap();
    let loaded: Vec<TaskId> = rows.iter().map(|row| row.id.clone()).collect();
    assert_eq!(loaded, ids);
    assert!(related_summaries(&conn, &[]).unwrap().is_empty());

    let missing = test_id("MSS", 0);
    let error = super::batch::load_rows_by_ids(
        &conn,
        &[ids[0].clone(), missing],
        super::batch::Projection::Summary,
    )
    .unwrap_err();
    assert!(matches!(error, StoreError::NotFound));

    // Duplicate requested IDs keep the prior `NotFound` behavior rather than duplicating rows.
    let duplicate = super::batch::load_rows_by_ids(
        &conn,
        &[ids[0].clone(), ids[0].clone()],
        super::batch::Projection::Summary,
    );
    assert!(matches!(duplicate, Err(StoreError::NotFound)));
}

#[test]
fn claimable_pages_advance_strictly_after_the_last_returned_task() {
    let conn = initialized_connection();
    let worker = WorkerId::new("0000000000000001").unwrap();
    insert_worker(&conn, &worker, "approved", 0);
    let low = test_id("QWE", 0);
    let high_old = test_id("HGH", 0);
    let high_new = test_id("HGH", 1);
    let normal = test_id("NRM", 0);
    seed_prioritized(&conn, &low, protocol::TaskPriority::Low, 10);
    seed_prioritized(&conn, &normal, protocol::TaskPriority::Normal, 20);
    seed_prioritized(&conn, &high_new, protocol::TaskPriority::High, 30);
    seed_prioritized(&conn, &high_old, protocol::TaskPriority::High, 30);

    let inventory = inventory(&[]);
    let mut after: Option<QueuedCursor> = None;
    let mut seen = Vec::new();
    let mut pages = 0;
    loop {
        let page =
            claimable_for_worker_page(&conn, &worker, Some(&inventory), after.as_ref(), 2).unwrap();
        seen.extend(page.tasks.iter().cloned());
        pages += 1;
        assert!(pages <= 4, "pagination must advance");
        match page.next {
            Some(cursor) => {
                assert!(!page.tasks.is_empty());
                after = Some(cursor);
            }
            None => break,
        }
    }
    assert_eq!(
        seen,
        vec![high_old, high_new, normal, low],
        "claim order is priority DESC, then created_at_ms ASC, id ASC"
    );
    assert_eq!(
        pages, 3,
        "a full final page is followed by one empty exhausted page"
    );
}

#[test]
fn queued_positions_are_deterministic_and_exclude_non_queued_tasks() {
    let conn = initialized_connection();
    let early = test_id("QP", 0);
    let later = test_id("QP", 1);
    let missing = test_id("QP", 2);
    let held = test_id("QP", 9);
    seed_prioritized(&conn, &later, protocol::TaskPriority::High, 2);
    seed_prioritized(&conn, &early, protocol::TaskPriority::Low, 1);
    let tx = conn.unchecked_transaction().unwrap();
    seed_held(&tx, &held, &held, 1, &definition("held"), 1);
    tx.commit().unwrap();

    let positions =
        queued_positions(&conn, &[missing, later.clone(), held, early.clone()]).unwrap();
    let ids: Vec<TaskId> = positions
        .iter()
        .map(|position| position.id.clone())
        .collect();
    assert_eq!(ids, vec![early.clone(), later.clone()]);
    assert_eq!(positions[0].priority_rank, 0);
    assert_eq!(positions[1].priority_rank, 2);
    assert!(queued_positions(&conn, &[]).unwrap().is_empty());
}

#[test]
fn task_tree_walks_use_the_task_primary_key_and_parent_indexes() {
    let conn = initialized_connection();
    let ancestors = super::tree::explain_tree(&conn, TaskTreeDirection::Ancestors)
        .unwrap()
        .join("\n");
    assert!(
        ancestors.contains("SEARCH tasks USING INDEX"),
        "{ancestors}"
    );
    assert!(ancestors.contains("SEARCH t USING INDEX"), "{ancestors}");

    let descendants = super::tree::explain_tree(&conn, TaskTreeDirection::Descendants)
        .unwrap()
        .join("\n");
    assert!(
        descendants.contains("SEARCH tasks USING COVERING INDEX"),
        "{descendants}"
    );
    assert!(
        descendants.contains("SEARCH t USING INDEX idx_tasks_parent (parent_task_id=?)"),
        "{descendants}"
    );
}
