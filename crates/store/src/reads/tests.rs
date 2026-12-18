//! Unit regressions for the batched Task read models.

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

fn seed(conn: &Connection, prefix: usize, count: usize, now_ms: i64) {
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..count {
        let id = seed_id(prefix, index);
        let definition = definition("seeded");
        crate::tasks::insert_task(
            &tx,
            &crate::tasks::NewTask {
                id: &id,
                root_task_id: &id,
                depth: 1,
                owner_worker_id: None,
                created_by_worker_id: None,
            },
            &definition,
            now_ms,
        )
        .unwrap();
        let row = crate::task_row::load_task(&tx, &id).unwrap();
        crate::tasks::transition_task(&tx, &row, TaskStatus::Queued, now_ms).unwrap();
    }
    tx.commit().unwrap();
}

/// A Snapshot issues the same fixed number of statements whatever the Task count is;
/// only crossing a parameter chunk (500 IDs) may add statements.
#[test]
fn snapshot_statement_count_is_independent_of_task_count_within_a_chunk() {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
    crate::tasks::insert_task(
        &tx,
        &crate::tasks::NewTask {
            id,
            root_task_id: id,
            depth: 1,
            owner_worker_id: None,
            created_by_worker_id: None,
        },
        &def,
        created_at_ms,
    )
    .unwrap();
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
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
    crate::tasks::insert_task(
        &tx,
        &crate::tasks::NewTask {
            id: &blocked,
            root_task_id: &blocked,
            depth: 1,
            owner_worker_id: None,
            created_by_worker_id: None,
        },
        &blocked_def,
        0,
    )
    .unwrap();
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
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
    seed(&conn, 0, 1, 1);
    let id = seed_id(0, 0);
    let sql = format!("{} WHERE t.id = ?1", crate::task_row::full_select());
    let row = conn
        .query_row(&sql, [id.as_str()], crate::task_row::task_row)
        .unwrap();
    assert_eq!(row.id, id);
    assert_eq!(row.status, Some(TaskStatus::Queued));
    assert_eq!(row.title, "seeded");
}

/// A stored status outside the canonical set is corrupt internal state, not client input.
#[test]
fn corrupt_task_status_is_an_internal_storage_error() {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
    seed(&conn, 0, 1, 1);
    conn.execute("UPDATE tasks SET status = 'bogus'", [])
        .unwrap();
    let error = crate::task_row::load_task(&conn, &seed_id(0, 0)).unwrap_err();
    assert!(matches!(error, StoreError::Sqlite(_)), "{error:?}");
}

/// A stored identifier outside the canonical format is corrupt internal state, not input.
#[test]
fn corrupt_stored_task_id_is_an_internal_storage_error() {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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

    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
    let tx = conn.unchecked_transaction().unwrap();

    let root = test_id("TREE", 0);
    let root_def = definition("root");
    crate::tasks::insert_task(
        &tx,
        &crate::tasks::NewTask {
            id: &root,
            root_task_id: &root,
            depth: 1,
            owner_worker_id: None,
            created_by_worker_id: None,
        },
        &root_def,
        1,
    )
    .unwrap();

    // One unfinished sibling dependency, so every child's `blockedBy` is non-empty.
    let dep = test_id("DEP", 0);
    let dep_def: protocol::TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "dep",
        "prompt": "p",
        "parentTaskId": root.as_str(),
    }))
    .unwrap();
    crate::tasks::insert_task(
        &tx,
        &crate::tasks::NewTask {
            id: &dep,
            root_task_id: &root,
            depth: 2,
            owner_worker_id: None,
            created_by_worker_id: None,
        },
        &dep_def,
        1,
    )
    .unwrap();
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
        crate::tasks::insert_task(
            &tx,
            &crate::tasks::NewTask {
                id: &id,
                root_task_id: &root,
                depth: 2,
                owner_worker_id: None,
                created_by_worker_id: None,
            },
            &def,
            1,
        )
        .unwrap();
    }
    tx.commit().unwrap();

    // The Record tree fetches one edge set per batch of full records.
    let (tree, dep_queries) =
        count_statements_containing(&conn, "FROM task_dependencies WHERE task_id IN", |conn| {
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
        count_statements_containing(&conn, "FROM task_dependencies WHERE task_id IN", |conn| {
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
        count_statements_containing(&conn, "FROM task_dependencies WHERE task_id IN", |conn| {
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
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();

    // A parent with N children; each child also declares the parent as a dependency, so both
    // the dependency and blocked-dependency projections have real rows to bind.
    let parent = test_id("PRNT", 0);
    let parent_def = definition("parent");
    let tx = conn.unchecked_transaction().unwrap();
    crate::tasks::insert_task(
        &tx,
        &crate::tasks::NewTask {
            id: &parent,
            root_task_id: &parent,
            depth: 1,
            owner_worker_id: None,
            created_by_worker_id: None,
        },
        &parent_def,
        1,
    )
    .unwrap();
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
            crate::tasks::insert_task(
                &tx,
                &crate::tasks::NewTask {
                    id: &id,
                    root_task_id: &parent,
                    depth: 2,
                    owner_worker_id: None,
                    created_by_worker_id: None,
                },
                &def,
                1,
            )
            .unwrap();
        }
        tx.commit().unwrap();
    };

    add_children(0..10);
    let ids: Vec<TaskId> = (0..10).map(|index| test_id("KD", index)).collect();
    let (small, small_count) =
        count_statements(&conn, |conn| related_summaries(conn, &ids)).unwrap();
    assert_eq!(small.len(), 10);
    assert!(small.iter().all(|summary| summary.blocked_by.len() == 1));
    // Measured: one row statement plus one per batched derived lookup (dependencies and
    // blocked dependencies for the related summaries).
    assert_eq!(
        small_count, 3,
        "ten relatives cost three statements, saw {small_count}"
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
        crate::tasks::insert_task(
            &tx,
            &crate::tasks::NewTask {
                id,
                root_task_id: id,
                depth: 1,
                owner_worker_id: None,
                created_by_worker_id: None,
            },
            &def,
            0,
        )
        .unwrap();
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
        crate::tasks::insert_task(
            &tx,
            &crate::tasks::NewTask {
                id,
                root_task_id: id,
                depth: 1,
                owner_worker_id: None,
                created_by_worker_id: None,
            },
            &def,
            0,
        )
        .unwrap();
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
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
/// coordination state agree across list/snapshot summaries, full records, and related reads.
#[test]
fn snapshot_record_and_related_projections_agree_on_shared_fields() {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
        crate::tasks::insert_task(
            &tx,
            &crate::tasks::NewTask {
                id,
                root_task_id: &root,
                depth,
                owner_worker_id: None,
                created_by_worker_id: None,
            },
            &def,
            1,
        )
        .unwrap();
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
    assert_eq!(summary.state, record.state);
    assert_eq!(summary.dependencies, record.task.dependencies);
    assert_eq!(summary.blocked_by, record.blocked_by);
    assert_eq!(summary.created_at_ms, record.created_at_ms);
    assert_eq!(summary.updated_at_ms, record.updated_at_ms);

    assert_eq!(related.id, record.id);
    assert_eq!(related.parent_task_id, record.task.parent_task_id);
    assert_eq!(related.depth, record.depth);
    assert_eq!(related.title, record.task.title);
    assert_eq!(related.state, record.state);
    assert_eq!(related.dependencies, record.task.dependencies);
    assert_eq!(related.blocked_by, record.blocked_by);
}

#[test]
fn large_task_pages_resume_at_the_last_delivered_summary_and_clip_the_tree() {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn, false).unwrap();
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
        crate::tasks::insert_task(
            &tx,
            &crate::tasks::NewTask {
                id: &id,
                root_task_id: &root,
                depth: if index == 0 { 1 } else { 2 },
                owner_worker_id: None,
                created_by_worker_id: None,
            },
            &def,
            0,
        )
        .unwrap();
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
