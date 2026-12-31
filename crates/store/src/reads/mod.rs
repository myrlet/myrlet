//! Bounded Task read models: detail, tree traversal, Snapshot page, and claimability.
//!
//! A page or tree is loaded as Task rows first, then every derived field is batch-fetched
//! for the unique bounded Task-ID set (see [`batch`]). Query count therefore stays constant
//! as the page grows, apart from parameter chunking.
//!
//! The submodules split the read surface by responsibility: [`batch`] assembles derived
//! fields, [`list`] owns filtered list queries and their keyset continuation, [`tree`] walks
//! ancestors and descendants, [`queue`] owns queued definition/wakeup scans, and
//! [`claimable`] scans queued Tasks a Worker may claim.

mod batch;
mod claimable;
mod list;
mod queue;
mod tree;

use std::collections::HashSet;
use std::io;

use rusqlite::Connection;

use protocol::{
    BlockingDependency, EligibilityDiagnostics, GlobalSnapshot, TaskCursor, TaskEligibility,
    TaskId, TaskListQuery, TaskListResponse, TaskRecord, TaskStatus, WorkerId,
};

use crate::error::{stored_id, StoreError};
use crate::inventory;
use crate::task_row::{list_task_rows, load_task, TaskRow};

pub use claimable::{claimable_for_worker, claimable_for_worker_page, ClaimablePage};
#[cfg(any(test, feature = "test-support"))]
pub use queue::explain_queued_scan;
pub use queue::{
    list_queued_tasks, queued_positions, queued_task_definition, QueuedCursor, QueuedPage,
};
pub use tree::get_task_tree;

/// Largest number of Task IDs bound into one SQL statement.
///
/// Every batched lookup binds one Task ID per `IN (...)` parameter. SQLite's default bound
/// is 999 placeholders; 500 leaves headroom for the statement's fixed parameters. A page or
/// tree larger than this is fetched in successive chunks of this size.
pub const PARAM_CHUNK: usize = 500;

/// Full rows include Result, link metadata and potentially large definition inputs.
const RECORD_BATCH: usize = 16;

/// One Task record assembled from the same batched derived data as every other read.
pub(crate) use batch::record;

/// Declared dependencies of a Task, from the shared batched edge projection.
pub(crate) use batch::dependencies;

/// Declared dependencies that are not yet `finished`, from the shared batched edge projection.
pub(crate) use batch::blocked_dependencies;

/// `?,?,?` clause builder shared with the Round readers.
pub(crate) use batch::placeholders;

/// One-hop related summaries for a bounded ID set, batched like every other read.
pub(crate) use batch::related_summaries;

/// Claimability page for a Worker row the caller already loaded.
pub(crate) use claimable::claimable_for_worker_row;

/// One authoritative Task record with its claim, blocking dependencies, latest Result,
/// and subtree counts. Snapshot and list reads never attach the Result text.
pub fn get_task(conn: &Connection, task_id: &TaskId) -> Result<TaskRecord, StoreError> {
    batch::record(conn, &load_task(conn, task_id)?)
}

/// Only the boundary millisecond can gain a later failure with a smaller ID.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FailedTaskCursor {
    pub terminal_at_ms: i64,
    pub id: TaskId,
    prior_ids: Vec<TaskId>,
}

const FAILED_TASK_WATERMARK_SQL: &str = "SELECT terminal_at_ms, id FROM tasks \
     INDEXED BY idx_tasks_failed_terminal \
     WHERE status = 'failed' AND terminal_at_ms IS NOT NULL \
     ORDER BY terminal_at_ms DESC, id DESC";

const FAILED_TASKS_AFTER_SQL: &str = "SELECT id, terminal_at_ms FROM tasks \
     INDEXED BY idx_tasks_failed_terminal \
     WHERE status = 'failed' AND terminal_at_ms IS NOT NULL \
       AND terminal_at_ms >= ?1 \
     ORDER BY terminal_at_ms ASC, id ASC";

/// Latest failed-Task watermark, including archived Tasks and ignoring legacy NULL stamps.
pub(crate) fn failed_task_watermark(
    conn: &Connection,
) -> Result<Option<FailedTaskCursor>, StoreError> {
    let mut statement = conn.prepare(FAILED_TASK_WATERMARK_SQL)?;
    let mut rows = statement.query([])?;
    let Some(first) = rows.next()? else {
        return Ok(None);
    };
    let mut cursor = FailedTaskCursor {
        terminal_at_ms: first.get(0)?,
        id: stored_id("tasks.id", first.get(1)?)?,
        prior_ids: Vec::new(),
    };
    while let Some(row) = rows.next()? {
        if row.get::<_, i64>(0)? != cursor.terminal_at_ms {
            break;
        }
        cursor.prior_ids.push(stored_id("tasks.id", row.get(1)?)?);
    }
    Ok(Some(cursor))
}

/// Revisit the boundary before advancing, counting only unseen failures toward the limit.
pub(crate) fn failed_tasks_after(
    conn: &Connection,
    after: Option<&FailedTaskCursor>,
    limit: usize,
) -> Result<Vec<FailedTaskCursor>, StoreError> {
    let mut stamp = after.map_or(i64::MIN, |cursor| cursor.terminal_at_ms);
    let mut seen = HashSet::new();
    if let Some(cursor) = after {
        seen.extend(cursor.prior_ids.iter().cloned());
        seen.insert(cursor.id.clone());
    }
    let mut statement = conn.prepare(FAILED_TASKS_AFTER_SQL)?;
    let mut rows = statement.query([stamp])?;
    let mut page = Vec::new();
    while page.len() < limit {
        let Some(row) = rows.next()? else { break };
        let terminal_at_ms = row.get(1)?;
        if stamp != terminal_at_ms {
            seen.clear();
            stamp = terminal_at_ms;
        }
        let id: TaskId = stored_id("tasks.id", row.get(0)?)?;
        if seen.contains(&id) {
            continue;
        }
        page.push(FailedTaskCursor {
            terminal_at_ms,
            id: id.clone(),
            prior_ids: seen.iter().cloned().collect(),
        });
        seen.insert(id);
    }
    Ok(page)
}

/// Count bytes after JSON escaping, including the array brackets and separators.
pub(crate) const PAGE_BYTES: usize = 2 * 1024 * 1024;

struct ByteCount(usize);

impl io::Write for ByteCount {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.0 = self.0.saturating_add(buffer.len());
        Ok(buffer.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

fn serialized_len<T: serde::Serialize>(item: &T) -> Result<usize, serde_json::Error> {
    let mut count = ByteCount(0);
    serde_json::to_writer(&mut count, item)?;
    Ok(count.0)
}

/// Always include the first
/// record so even a single large object cannot strand a keyset cursor.
fn bounded_page<R, T: serde::Serialize>(
    source: &[R],
    batch_size: usize,
    load: impl Fn(&[R]) -> Result<Vec<T>, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let mut page = Vec::new();
    let mut used: usize = 2; // array brackets
    for chunk in source.chunks(batch_size) {
        for item in load(chunk)? {
            used = used.saturating_add(serialized_len(&item)? + usize::from(!page.is_empty()));
            if used > PAGE_BYTES && !page.is_empty() {
                return Ok(page);
            }
            page.push(item);
        }
    }
    Ok(page)
}

/// Consistent cluster read: Workers plus a bounded page of newest Tasks.
pub fn list_snapshot(
    conn: &Connection,
    online_map: &HashSet<WorkerId>,
    latest_metrics: &std::collections::HashMap<WorkerId, protocol::WorkerMetricSampleRecord>,
    max_tasks: usize,
    now_ms: i64,
) -> Result<GlobalSnapshot, StoreError> {
    let total: i64 = conn.query_row("SELECT COUNT(*) FROM tasks", [], |row| row.get(0))?;
    let total_tasks = u64::try_from(total).unwrap_or(0);
    let rows = list_task_rows(conn, max_tasks)?;
    let tasks = bounded_page(&rows, PARAM_CHUNK, |chunk| batch::summaries(conn, chunk))?;
    Ok(GlobalSnapshot {
        generated_at_ms: now_ms,
        tasks_truncated: total_tasks > tasks.len() as u64,
        total_tasks,
        workers: inventory::list_workers(conn, online_map, latest_metrics)?,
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
    list_tasks_for_worker(conn, query, None)
}

/// Bounded, filtered, keyset-paginated Task summaries for a Worker credential.
///
/// Only Tasks in Spaces the Worker may read are counted and returned; the same filters and
/// keyset continuation apply within that Space boundary.
pub fn list_tasks_for_worker(
    conn: &Connection,
    query: &TaskListQuery,
    worker: Option<&WorkerId>,
) -> Result<TaskListResponse, StoreError> {
    // One Worker approval lookup serves both the total count and the page statement.
    let (total_tasks, rows, truncated) = list::list_and_count(conn, query, worker)?;
    let tasks = bounded_page(&rows, PARAM_CHUNK, |chunk| batch::summaries(conn, chunk))?;
    let truncated = truncated || tasks.len() < rows.len();
    let next_cursor = tasks.last().filter(|_| truncated).map(|task| {
        TaskCursor {
            created_at_ms: task.created_at_ms,
            id: task.id.clone(),
        }
        .encode()
    });
    Ok(TaskListResponse {
        truncated,
        total_tasks,
        next_cursor,
        tasks,
    })
}

/// Whether one Task is claimable right now, and which prerequisites still block it.
///
/// The caller supplies the diagnostics it already computed: the base read never invents a
/// placeholder fleet observation. A caller that only needs base claimability passes the
/// empty/default diagnostics deliberately.
pub(crate) fn eligibility(
    conn: &Connection,
    row: &TaskRow,
    diagnostics: EligibilityDiagnostics,
) -> Result<TaskEligibility, StoreError> {
    let blocked_by: Vec<BlockingDependency> = blocked_dependencies(conn, &row.id)?;
    let claimable = row.status == TaskStatus::Queued && blocked_by.is_empty();
    Ok(TaskEligibility {
        task_id: row.id.clone(),
        claimable,
        blocked_by,
        diagnostics,
    })
}

#[cfg(any(test, feature = "test-support"))]
pub use list::{explain_global_task_list, explain_task_list, list_filtered_task_rows};

#[cfg(test)]
mod tests;
