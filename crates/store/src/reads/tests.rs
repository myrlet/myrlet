//! Unit regressions for the batched Task read models.

use std::collections::HashSet;

use protocol::{
    RoleName, SpaceId, TaskCursor, TaskId, TaskListQuery, TaskStatus, TaskTreeDirection, WorkerId,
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

fn inventory(capabilities: &[&str]) -> protocol::WorkerInventory {
    serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": capabilities,
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap()
}

fn insert_worker(conn: &Connection, worker: &WorkerId) {
    conn.execute(
        "INSERT INTO workers (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
         VALUES (?1, 'x', 0, 'approved', 'worker', 0)",
        [worker.as_str()],
    )
    .unwrap();
}

mod pagination;
mod projections;
mod query_plans;
mod queue_scans;
mod relations;
