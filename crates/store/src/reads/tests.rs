//! Unit regressions for the batched Task read models.

use super::*;
use crate::schema;

fn definition(title: &str) -> myrlet_protocol::TaskDefinition {
    serde_json::from_value(serde_json::json!({ "title": title, "prompt": "p" })).unwrap()
}

fn seed(conn: &Connection, prefix: usize, count: usize, now_ms: i64) {
    let tx = conn.unchecked_transaction().unwrap();
    for index in 0..count {
        let id = TaskId::new(format!("task_{prefix:02}{index:06}"));
        let definition = definition("seeded");
        crate::tasks::insert_task(
            &tx,
            &crate::tasks::NewTask {
                id: &id,
                root_task_id: &id,
                depth: 1,
                owner_worker_id: None,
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
    schema::initialize(&conn).unwrap();
    seed(&conn, 0, 5, 1);
    let (small, small_count) =
        count_statements(&conn, |conn| list_snapshot(conn, &HashSet::new(), 1_000, 1)).unwrap();
    assert_eq!(small.tasks.len(), 5);
    seed(&conn, 1, 200, 2);
    let (large, large_count) =
        count_statements(&conn, |conn| list_snapshot(conn, &HashSet::new(), 1_000, 1)).unwrap();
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
    schema::initialize(&conn).unwrap();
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

/// The wakeup scan pages through every queued Task exactly once in `(created_at_ms, id)`
/// order, even when all Tasks share one `created_at_ms`, and reports the end of the queue.
#[test]
fn queued_scan_pages_every_task_once_in_keyset_order() {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn).unwrap();
    // 205 Tasks at the same timestamp exercise the `id` tie-break of the keyset cursor.
    seed(&conn, 0, 205, 1);

    let mut seen = Vec::new();
    let mut cursor: Option<(i64, String)> = None;
    loop {
        let page = list_queued_tasks(
            &conn,
            cursor.as_ref().map(|(created, id)| (*created, id.as_str())),
            100,
        )
        .unwrap();
        seen.extend(page.tasks.iter().map(|(id, _)| id.to_string()));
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

fn inventory(capabilities: &[&str]) -> myrlet_protocol::WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": capabilities,
        "executorKinds": ["claude"],
    }))
    .unwrap()
}

/// A corrupt stored Task definition is an error from the claimable scan, never a silently
/// skipped Task that could hide an older eligible one.
#[test]
fn claimable_scan_propagates_a_corrupt_definition() {
    let conn = Connection::open_in_memory().unwrap();
    schema::initialize(&conn).unwrap();
    seed(&conn, 0, 1, 1);
    conn.execute("UPDATE tasks SET definition_json = 'not json'", [])
        .unwrap();
    let result = claimable_for_worker(&conn, Some(&inventory(&[])), 10);
    assert!(
        matches!(result, Err(StoreError::Json(_))),
        "a corrupt definition propagates instead of being skipped: {result:?}"
    );
}
