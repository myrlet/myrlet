//! Bounded Task read models: detail, tree traversal, Snapshot page, and claimability.
//!
//! A page or tree is loaded as Task rows first, then every derived field is batch-fetched
//! for the unique bounded Task-ID set (see [`batch`]). Query count therefore stays constant
//! as the page grows, apart from parameter chunking.

mod batch;

use std::collections::HashSet;

use rusqlite::{params, Connection};

use myrlet_protocol::{
    BlockingDependency, EligibilityDiagnostics, GlobalSnapshot, SubtreeCounts, TaskCursor,
    TaskEligibility, TaskId, TaskListQuery, TaskListResponse, TaskRecord, TaskStatus,
    TaskTreeDirection, TaskTreeResponse, WorkerId, SNAPSHOT_SCHEMA_VERSION,
};

use crate::error::StoreError;
use crate::events::latest_seq;
use crate::inventory;
use crate::task_row::{
    count_filtered_tasks, list_filtered_task_rows, list_task_rows, load_task, TaskRow,
};
use crate::tasks::blocked_dependencies;

/// Largest number of Task IDs bound into one SQL statement.
///
/// Every batched lookup binds one Task ID per `IN (...)` parameter. SQLite's default bound
/// is 999 placeholders; 500 leaves headroom for the statement's fixed parameters. A page or
/// tree larger than this is fetched in successive chunks of this size.
pub const PARAM_CHUNK: usize = 500;

/// Smallest bound `claimable_for_worker` inspects per keyset batch.
const CLAIM_SCAN_BATCH: usize = 256;

/// Derived per-status counts for the subtree rooted at `task_id` (inclusive).
pub fn subtree_counts(conn: &Connection, task_id: &TaskId) -> Result<SubtreeCounts, StoreError> {
    batch::subtree(conn, task_id)
}

/// One Task record assembled from the same batched derived data as every other read.
pub(crate) fn record(conn: &Connection, row: &TaskRow) -> Result<TaskRecord, StoreError> {
    batch::record(conn, row)
}

pub(crate) fn dependency_ids(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Vec<TaskId>, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT depends_on_task_id FROM task_deps WHERE task_id = ?1 \
         ORDER BY depends_on_task_id ASC",
    )?;
    let rows = stmt.query_map(params![task_id.as_str()], |row| row.get::<_, String>(0))?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(TaskId::new(row?));
    }
    Ok(ids)
}

/// One authoritative Task record with its claim, blocking dependencies, latest Result,
/// and subtree counts. Snapshot and list reads never attach the Result text.
pub fn get_task(conn: &Connection, task_id: &TaskId) -> Result<TaskRecord, StoreError> {
    batch::record(conn, &load_task(conn, task_id)?)
}

/// Bounded ancestor or descendant traversal; there is no view-fingerprint cursor.
pub fn get_task_tree(
    conn: &Connection,
    task_id: &TaskId,
    direction: TaskTreeDirection,
    max_depth: u8,
    limit: usize,
) -> Result<TaskTreeResponse, StoreError> {
    let start = load_task(conn, task_id)?;
    let mut ids: Vec<TaskId> = Vec::new();
    let mut truncated = false;
    match direction {
        TaskTreeDirection::Ancestors => {
            // One recursive walk collects the whole ancestor chain; no per-level reload.
            let mut stmt = conn.prepare(
                "WITH RECURSIVE chain(id, parent_task_id, depth) AS ( \
                     SELECT id, parent_task_id, 0 FROM tasks WHERE id = ?1 \
                     UNION ALL \
                     SELECT t.id, t.parent_task_id, c.depth + 1 \
                     FROM tasks t JOIN chain c ON t.id = c.parent_task_id \
                     WHERE c.depth < ?2 \
                 ) \
                 SELECT id, parent_task_id, depth FROM chain ORDER BY depth ASC",
            )?;
            let rows = stmt.query_map(params![task_id.as_str(), i64::from(max_depth)], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (raw_id, parent_id, depth) = row?;
                if ids.len() >= limit {
                    truncated = true;
                    break;
                }
                ids.push(TaskId::new(raw_id));
                if parent_id.is_none() {
                    break;
                }
                if depth >= i64::from(max_depth) {
                    truncated = true;
                    break;
                }
            }
        }
        TaskTreeDirection::Descendants => {
            let mut stmt = conn.prepare(
                "WITH RECURSIVE subtree(id, depth) AS ( \
                     SELECT id, 0 FROM tasks WHERE id = ?1 \
                     UNION ALL \
                     SELECT t.id, s.depth + 1 FROM tasks t JOIN subtree s ON t.parent_task_id = s.id \
                     WHERE s.depth <= ?2 \
                 ) \
                 SELECT id, depth FROM subtree ORDER BY depth ASC, id ASC LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![
                    task_id.as_str(),
                    i64::from(max_depth),
                    i64::try_from(limit).unwrap_or(i64::MAX).saturating_add(1)
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
            )?;
            let mut found = Vec::new();
            for row in rows {
                found.push(row?);
            }
            for (raw_id, depth) in found {
                if depth > i64::from(max_depth) || ids.len() >= limit {
                    truncated = true;
                    continue;
                }
                ids.push(TaskId::new(raw_id));
            }
        }
    }
    let rows = batch::load_rows_by_ids(conn, &ids)?;
    Ok(TaskTreeResponse {
        root_task_id: start.root_task_id,
        tasks: batch::records(conn, &rows)?,
        related: Vec::new(),
        related_truncated: false,
        truncated,
    })
}

/// Consistent cluster read: Workers plus a bounded page of newest Tasks and the event cursor.
pub fn list_snapshot(
    conn: &Connection,
    online_map: &HashSet<WorkerId>,
    max_tasks: usize,
    now_ms: i64,
) -> Result<GlobalSnapshot, StoreError> {
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM tasks", [], |row| row.get(0))?;
    let total_tasks = u64::try_from(total).unwrap_or(0);
    let rows = list_task_rows(conn, max_tasks)?;
    let tasks = batch::summaries(conn, &rows)?;
    Ok(GlobalSnapshot {
        schema_version: SNAPSHOT_SCHEMA_VERSION.to_string(),
        generated_at_ms: now_ms,
        event_cursor: latest_seq(conn)?,
        tasks_truncated: total_tasks > tasks.len() as u64,
        total_tasks,
        workers: inventory::list_workers(conn, online_map)?,
        tasks,
    })
}

/// Bounded, filtered, keyset-paginated Task summaries for `GET /v1/tasks`.
///
/// `total_tasks` counts every Task matching the filters, `truncated` says whether more
/// matches remain past this page, and `nextCursor` continues strictly after the last
/// returned Task by `(createdAtMs, id)`.
pub fn list_tasks(
    conn: &Connection,
    query: &TaskListQuery,
) -> Result<TaskListResponse, StoreError> {
    let total_tasks = count_filtered_tasks(conn, query)?;
    let (rows, truncated) = list_filtered_task_rows(conn, query)?;
    let next_cursor = truncated
        .then(|| {
            rows.last().map(|row| {
                TaskCursor {
                    created_at_ms: row.created_at_ms,
                    id: row.id.clone(),
                }
                .encode()
            })
        })
        .flatten();
    let tasks = batch::summaries(conn, &rows)?;
    Ok(TaskListResponse {
        truncated,
        total_tasks,
        next_cursor,
        event_cursor: latest_seq(conn)?,
        tasks,
    })
}

/// Whether one Task is claimable right now, and which prerequisites still block it.
///
/// Diagnostics are filled only by [`crate::eligibility::diagnose`]; this base read leaves
/// them at their defaults.
pub fn eligibility(conn: &Connection, task_id: &TaskId) -> Result<TaskEligibility, StoreError> {
    let row = load_task(conn, task_id)?;
    let blocked_by: Vec<BlockingDependency> = blocked_dependencies(conn, task_id)?;
    let claimable = row.status == TaskStatus::Queued && blocked_by.is_empty();
    Ok(TaskEligibility {
        task_id: task_id.clone(),
        claimable,
        blocked_by,
        diagnostics: EligibilityDiagnostics::default(),
    })
}

/// Oldest `queued` Tasks this Worker's latest inventory could run, bounded by `limit`.
///
/// Hard capability filtering happens before the limit: a keyset scan walks `queued` Tasks
/// in `(createdAtMs, id)` order, filters each batch, and collects eligible IDs until
/// `limit` is reached or the queued set is exhausted. Older eligible Tasks are therefore
/// never hidden behind an ineligible prefix. A corrupt stored definition is an error, never
/// a silently skipped Task.
pub fn claimable_for_worker(
    conn: &Connection,
    inventory: Option<&myrlet_protocol::WorkerInventory>,
    limit: usize,
) -> Result<Vec<TaskId>, StoreError> {
    let Some(inventory) = inventory else {
        return Ok(Vec::new());
    };
    if limit == 0 {
        return Ok(Vec::new());
    }
    let batch = i64::try_from(CLAIM_SCAN_BATCH.max(limit)).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(
        "SELECT id, created_at_ms, definition_json FROM tasks WHERE status = 'queued' \
         AND (?1 IS NULL OR created_at_ms > ?1 OR (created_at_ms = ?1 AND id > ?2)) \
         ORDER BY created_at_ms ASC, id ASC LIMIT ?3",
    )?;
    let mut claimable = Vec::new();
    let mut cursor: Option<(i64, String)> = None;
    loop {
        let rows = stmt
            .query_map(
                params![
                    cursor.as_ref().map(|(created_at_ms, _)| *created_at_ms),
                    cursor.as_ref().map(|(_, id)| id.as_str()),
                    batch
                ],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )?
            .collect::<Result<Vec<_>, _>>()?;
        let exhausted = i64::try_from(rows.len()).unwrap_or(i64::MAX) < batch;
        for (id, created_at_ms, definition_json) in rows {
            let definition: myrlet_protocol::TaskDefinition =
                serde_json::from_str(&definition_json)?;
            if crate::claim::supports(&definition.routing, inventory) {
                claimable.push(TaskId::new(id.clone()));
                if claimable.len() >= limit {
                    return Ok(claimable);
                }
            }
            cursor = Some((created_at_ms, id));
        }
        if exhausted {
            break;
        }
    }
    Ok(claimable)
}

/// Run `fetch` and report how many SQL statements began executing during it.
///
/// Every statement that starts running fires one `SQLITE_TRACE_STMT` event, including
/// re-executions of a cached statement, so the count is the number of store queries issued
/// while the trace was armed. A regression uses this to prove the query count is independent
/// of the number of Tasks on a page.
#[cfg(any(test, feature = "test-support"))]
pub fn count_statements<T>(
    conn: &Connection,
    fetch: impl FnOnce(&Connection) -> Result<T, StoreError>,
) -> Result<(T, usize), StoreError> {
    use std::ffi::{c_int, c_uint, c_void};
    use std::sync::atomic::{AtomicUsize, Ordering};

    use rusqlite::ffi;

    extern "C" fn tally(
        _event: c_uint,
        ctx: *mut c_void,
        _stmt: *mut c_void,
        _x: *mut c_void,
    ) -> c_int {
        // SAFETY: `ctx` is the `AtomicUsize` pointer armed below; SQLite dereferences it only
        // on this connection and the counter outlives every traced statement.
        let counter = unsafe { &*(ctx as *const AtomicUsize) };
        counter.fetch_add(1, Ordering::Relaxed);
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

    let counter = Box::new(AtomicUsize::new(0));
    let ctx = (&*counter as *const AtomicUsize)
        .cast_mut()
        .cast::<c_void>();
    // SAFETY: `conn.handle()` is a live connection for the call's duration; the trace
    // callback has the signature `sqlite3_trace_v2` expects, and `ctx` stays alive because
    // the guard below drops (unregisters) before `counter`.
    let handle = unsafe { conn.handle() };
    // SAFETY: registering a trace hook on the live handle with a matching lifetime.
    let armed = unsafe { ffi::sqlite3_trace_v2(handle, ffi::SQLITE_TRACE_STMT, Some(tally), ctx) };
    if armed != ffi::SQLITE_OK {
        return Err(StoreError::invalid("could not arm the statement trace"));
    }
    let _guard = TraceGuard { handle };
    let result = fetch(conn);
    Ok((result?, counter.load(Ordering::Relaxed)))
}

/// Oldest `queued` Tasks with their immutable definition, for wakeup scheduling.
///
/// The scan reads at most `limit` Tasks strictly after `after` — another Task's
/// `(created_at_ms, id)` keyset cursor — so repeated scans advance through the queue instead
/// of re-reading the same first page. `None` starts at the oldest Task. Returned with the
/// page is the cursor the *next* scan should resume from: `Some` while a further page exists,
/// `None` once the queue is exhausted, which tells the caller to wrap to the beginning.
pub fn list_queued_tasks(
    conn: &Connection,
    after: Option<(i64, &str)>,
    limit: usize,
) -> Result<QueuedPage, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, created_at_ms, definition_json FROM tasks WHERE status = 'queued' \
         AND (?1 IS NULL OR created_at_ms > ?1 OR (created_at_ms = ?1 AND id > ?2)) \
         ORDER BY created_at_ms ASC, id ASC LIMIT ?3",
    )?;
    // Fetch one extra row to learn whether a further page exists without a second query.
    let fetch = limit.saturating_add(1);
    let rows = stmt.query_map(
        params![
            after.map(|(created_at_ms, _)| created_at_ms),
            after.map(|(_, id)| id),
            i64::try_from(fetch).unwrap_or(i64::MAX)
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
            ))
        },
    )?;
    let mut page: Vec<(i64, String, TaskId, myrlet_protocol::TaskDefinition)> = Vec::new();
    for row in rows {
        let (id, created_at_ms, definition_json) = row?;
        page.push((
            created_at_ms,
            id.clone(),
            TaskId::new(id),
            serde_json::from_str::<myrlet_protocol::TaskDefinition>(&definition_json)?,
        ));
    }
    let more = page.len() > limit;
    page.truncate(limit);
    let next = page
        .last()
        .filter(|_| more)
        .map(|(created_at_ms, id, _, _)| (*created_at_ms, id.clone()));
    Ok(QueuedPage {
        tasks: page
            .into_iter()
            .map(|(_, _, id, definition)| (id, definition))
            .collect(),
        next,
    })
}

/// One bounded page of the wakeup scan: the Tasks and where a following scan resumes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueuedPage {
    pub tasks: Vec<(TaskId, myrlet_protocol::TaskDefinition)>,
    /// The `(created_at_ms, id)` cursor for the next page; `None` when the queue is exhausted.
    pub next: Option<(i64, String)>,
}

#[cfg(test)]
mod tests;
