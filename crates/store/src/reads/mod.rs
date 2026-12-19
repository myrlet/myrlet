//! Bounded Task read models: detail, tree traversal, Snapshot page, and claimability.
//!
//! A page or tree is loaded as Task rows first, then every derived field is batch-fetched
//! for the unique bounded Task-ID set (see [`batch`]). Query count therefore stays constant
//! as the page grows, apart from parameter chunking.

mod batch;
mod list;

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    BlockingDependency, Dependency, EligibilityDiagnostics, GlobalSnapshot, SpaceAccessLevel,
    TaskCursor, TaskEligibility, TaskId, TaskListQuery, TaskListResponse, TaskRecord, TaskStatus,
    TaskTreeDirection, TaskTreeResponse, WorkerId,
};

use crate::error::{stored_id, StoreError};
use crate::inventory;
use crate::task_row::{list_task_rows, load_task, TaskRow};
use list::count_filtered_tasks_for;
#[cfg(any(test, feature = "test-support"))]
pub use list::{explain_global_task_list, list_filtered_task_rows};

/// Largest number of Task IDs bound into one SQL statement.
///
/// Every batched lookup binds one Task ID per `IN (...)` parameter. SQLite's default bound
/// is 999 placeholders; 500 leaves headroom for the statement's fixed parameters. A page or
/// tree larger than this is fetched in successive chunks of this size.
pub const PARAM_CHUNK: usize = 500;

/// Full rows include Result, link metadata and potentially large definition inputs.
const RECORD_BATCH: usize = 16;

/// Smallest bound `claimable_for_worker` inspects per keyset batch.
const CLAIM_SCAN_BATCH: usize = 256;

/// One Task record assembled from the same batched derived data as every other read.
pub(crate) use batch::record;

pub(crate) fn dependencies(conn: &Connection, id: &TaskId) -> Result<Vec<Dependency>, StoreError> {
    Ok(batch::load_dependencies(conn, std::slice::from_ref(id))?
        .remove(id)
        .unwrap_or_default())
}

/// Declared dependencies that are not yet `finished`, from the shared batched projection.
pub(crate) use batch::blocked_dependencies;

/// `?,?,?` clause builder shared with the Round readers.
pub(crate) use batch::placeholders;

/// One-hop related summaries for a bounded ID set, batched like every other read.
pub(crate) use batch::related_summaries;

/// One authoritative Task record with its claim, blocking dependencies, latest Result,
/// and subtree counts. Snapshot and list reads never attach the Result text.
pub fn get_task(conn: &Connection, task_id: &TaskId) -> Result<TaskRecord, StoreError> {
    batch::record(conn, &load_task(conn, task_id)?)
}

/// Count bytes after JSON escaping, including the array brackets and separators.
pub(crate) const PAGE_BYTES: usize = 2 * 1024 * 1024;

/// Always include the first
/// record so even a single large object cannot strand a keyset cursor.
fn bounded_page<R, T: serde::Serialize>(
    source: &[R],
    batch_size: usize,
    load: impl Fn(&[R]) -> Result<Vec<T>, StoreError>,
) -> Result<Vec<T>, StoreError> {
    let mut page = Vec::new();
    let mut encoded = Vec::new();
    let mut used = 2; // array brackets
    for chunk in source.chunks(batch_size) {
        for item in load(chunk)? {
            encoded.clear();
            serde_json::to_writer(&mut encoded, &item)?;
            used += encoded.len() + usize::from(!page.is_empty());
            if used > PAGE_BYTES && !page.is_empty() {
                return Ok(page);
            }
            page.push(item);
        }
    }
    Ok(page)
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
                ids.push(stored_id("tasks.id", raw_id)?);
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
                ids.push(stored_id("tasks.id", raw_id)?);
            }
        }
    }
    // A full Task may include large Result and Deliverable bodies. Only materialize a
    // small batch at a time, stopping as soon as the page is full.
    let tasks = bounded_page(&ids, RECORD_BATCH, |ids| {
        let rows = batch::load_rows_by_ids(conn, ids, batch::Projection::Record)?;
        batch::records(conn, &rows)
    })?;
    truncated |= tasks.len() < ids.len();
    Ok(TaskTreeResponse {
        root_task_id: start.root_task_id,
        tasks,
        related: Vec::new(),
        related_truncated: false,
        truncated,
    })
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
    let total_tasks = count_filtered_tasks_for(conn, query, worker)?;
    let (rows, truncated) = list::list_filtered_task_rows_for(conn, query, worker)?;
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
    let claimable = row.status == Some(TaskStatus::Queued) && blocked_by.is_empty();
    Ok(TaskEligibility {
        task_id: row.id.clone(),
        claimable,
        blocked_by,
        diagnostics,
    })
}

/// Position in the queued claim/wakeup scan order
/// `(priority DESC, created_at_ms ASC, id ASC)`; the scan resumes strictly after it.
///
/// This is Hub-internal scheduling state, never a wire cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedCursor {
    pub priority_rank: i64,
    pub created_at_ms: i64,
    pub id: TaskId,
}

/// Queued Tasks in claim order — higher priority first, then FIFO `(created_at_ms, id)` —
/// starting strictly after a cursor. Both the claimable scan and the wakeup scan page over
/// exactly this order.
const QUEUED_KEYSET_SQL: &str =
    "SELECT id, created_at_ms, definition_json, title, space_id, parent_task_id, \
             source_task_id, handle, priority \
     FROM tasks WHERE status = 'queued' \
     AND (priority < ?1 OR (priority = ?1 AND (created_at_ms > ?2 \
          OR (created_at_ms = ?2 AND id > ?3)))) \
     ORDER BY priority DESC, created_at_ms ASC, id ASC LIMIT ?4";

/// Bounds for [`QUEUED_KEYSET_SQL`]; an empty cursor starts before every queued Task.
fn queued_keyset_bounds(after: Option<&QueuedCursor>) -> (i64, i64, &str) {
    after.map_or((i64::MAX, i64::MIN, ""), |cursor| {
        (
            cursor.priority_rank,
            cursor.created_at_ms,
            cursor.id.as_str(),
        )
    })
}

/// Rebuild one queued Task's definition from the stored payload and its dedicated columns.
#[allow(clippy::too_many_arguments)]
fn queued_definition(
    raw: &str,
    title: &str,
    space_id: String,
    parent_task_id: Option<String>,
    source_task_id: Option<String>,
    handle: Option<String>,
    priority_rank: i64,
) -> Result<protocol::TaskDefinition, StoreError> {
    let priority = protocol::TaskPriority::from_rank(priority_rank)
        .ok_or_else(|| StoreError::corrupt("stored queued Task priority rank is out of range"))?;
    let parent_task_id = parent_task_id
        .map(|raw| stored_id("tasks.parent_task_id", raw))
        .transpose()?;
    let source_task_id = source_task_id
        .map(|raw| stored_id("tasks.source_task_id", raw))
        .transpose()?;
    let handle = handle
        .map(|raw| {
            protocol::TaskHandle::new(raw)
                .map_err(|_| StoreError::corrupt("stored queued Task handle is invalid"))
        })
        .transpose()?;
    let space_id = protocol::SpaceId::new(space_id);
    crate::task_row::stored_definition(
        raw,
        title,
        &space_id,
        handle.as_ref(),
        priority,
        parent_task_id.as_ref(),
        source_task_id.as_ref(),
    )
}

/// One page of claimable `queued` Tasks in claim order, with the position to resume after
/// the last Task in the page.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ClaimablePage {
    pub tasks: Vec<TaskId>,
    /// Resume strictly after this position; `None` once the queue was exhausted before the
    /// page limit was reached.
    pub next: Option<QueuedCursor>,
}

fn scan_claimable_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    inventory: Option<&protocol::WorkerInventory>,
    after: Option<&QueuedCursor>,
    limit: usize,
) -> Result<ClaimablePage, StoreError> {
    let Some(inventory) = inventory else {
        return Ok(ClaimablePage::default());
    };
    if limit == 0 {
        return Ok(ClaimablePage::default());
    }
    let mut accessible: std::collections::HashMap<protocol::SpaceId, bool> =
        std::collections::HashMap::new();
    let batch = i64::try_from(CLAIM_SCAN_BATCH.max(limit)).unwrap_or(i64::MAX);
    let mut stmt = conn.prepare(QUEUED_KEYSET_SQL)?;
    let mut claimable = Vec::new();
    let mut cursor: Option<QueuedCursor> = after.cloned();
    loop {
        let (after_priority, after_ms, after_id) = queued_keyset_bounds(cursor.as_ref());
        let rows = stmt
            .query_map(params![after_priority, after_ms, after_id, batch], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, Option<String>>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, i64>(8)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        let exhausted = i64::try_from(rows.len()).unwrap_or(i64::MAX) < batch;
        for (
            id,
            created_at_ms,
            definition_json,
            title,
            space_id,
            parent,
            source,
            handle,
            priority_rank,
        ) in rows
        {
            let task_id: TaskId = stored_id("tasks.id", id)?;
            let definition = queued_definition(
                &definition_json,
                &title,
                space_id,
                parent,
                source,
                handle,
                priority_rank,
            )?;
            let allowed = match accessible.get(&definition.space_id) {
                Some(allowed) => *allowed,
                None => {
                    let allowed = crate::grants::has_access(
                        conn,
                        worker_id,
                        &definition.space_id,
                        SpaceAccessLevel::Collaborate,
                    )?;
                    accessible.insert(definition.space_id.clone(), allowed);
                    allowed
                }
            };
            let row_cursor = QueuedCursor {
                priority_rank,
                created_at_ms,
                id: task_id.clone(),
            };
            cursor = Some(row_cursor.clone());
            if allowed && definition.is_supported_by(inventory) {
                claimable.push(task_id);
                if claimable.len() >= limit {
                    return Ok(ClaimablePage {
                        tasks: claimable,
                        next: Some(row_cursor),
                    });
                }
            }
        }
        if exhausted {
            break;
        }
    }
    Ok(ClaimablePage {
        tasks: claimable,
        next: None,
    })
}

/// Claimable `queued` Tasks this Worker's latest inventory could run, in claim order, bounded
/// by `limit`.
///
/// Hard capability filtering happens before the limit: a keyset scan walks `queued` Tasks in
/// claim order (priority descending, then FIFO `(createdAtMs, id)`), filters each batch, and
/// collects eligible IDs until `limit` is reached or the queued set is exhausted. Higher
/// priority and older eligible Tasks are therefore never hidden behind an ineligible prefix.
/// A corrupt stored definition is an error, never a silently skipped Task.
pub fn claimable_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    inventory: Option<&protocol::WorkerInventory>,
    limit: usize,
) -> Result<Vec<TaskId>, StoreError> {
    Ok(scan_claimable_for_worker(conn, worker_id, inventory, None, limit)?.tasks)
}

/// One page of claimable `queued` Tasks strictly after `after`, in claim order.
pub fn claimable_for_worker_page(
    conn: &Connection,
    worker_id: &WorkerId,
    inventory: Option<&protocol::WorkerInventory>,
    after: Option<&QueuedCursor>,
    limit: usize,
) -> Result<ClaimablePage, StoreError> {
    scan_claimable_for_worker(conn, worker_id, inventory, after, limit)
}

/// One bounded page of `queued` Tasks in claim order, with their immutable definition, for
/// wakeup scheduling.
///
/// The scan reads at most `limit` Tasks strictly after `after` — a [`QueuedCursor`] — so
/// repeated scans advance through the queue instead of re-reading the same first page.
/// `None` starts at the highest-priority oldest Task. Returned with the page is the cursor
/// the *next* scan should resume from: `Some` while a further page exists, `None` once the
/// queue is exhausted, which tells the caller to wrap to the beginning.
pub fn list_queued_tasks(
    conn: &Connection,
    after: Option<&QueuedCursor>,
    limit: usize,
) -> Result<QueuedPage, StoreError> {
    let mut stmt = conn.prepare(QUEUED_KEYSET_SQL)?;
    // Fetch one extra row to learn whether a further page exists without a second query.
    let fetch = limit.saturating_add(1);
    let (after_priority, after_ms, after_id) = queued_keyset_bounds(after);
    let rows = stmt.query_map(
        params![
            after_priority,
            after_ms,
            after_id,
            i64::try_from(fetch).unwrap_or(i64::MAX)
        ],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
                row.get::<_, Option<String>>(5)?,
                row.get::<_, Option<String>>(6)?,
                row.get::<_, Option<String>>(7)?,
                row.get::<_, i64>(8)?,
            ))
        },
    )?;
    let mut page: Vec<(QueuedCursor, protocol::TaskDefinition)> = Vec::new();
    for row in rows {
        let (
            id,
            created_at_ms,
            definition_json,
            title,
            space_id,
            parent,
            source,
            handle,
            priority_rank,
        ) = row?;
        let id = stored_id("tasks.id", id)?;
        let definition = queued_definition(
            &definition_json,
            &title,
            space_id,
            parent,
            source,
            handle,
            priority_rank,
        )?;
        page.push((
            QueuedCursor {
                priority_rank,
                created_at_ms,
                id,
            },
            definition,
        ));
    }
    let more = page.len() > limit;
    page.truncate(limit);
    let next = page
        .last()
        .filter(|_| more)
        .map(|(cursor, _)| cursor.clone());
    Ok(QueuedPage {
        tasks: page
            .into_iter()
            .map(|(cursor, definition)| (cursor.id, definition))
            .collect(),
        next,
    })
}

/// The immutable definition of one currently `queued` Task, or `None` when it is absent or
/// no longer queued.
pub fn queued_task_definition(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Option<protocol::TaskDefinition>, StoreError> {
    let row = conn
        .query_row(
            "SELECT definition_json, title, space_id, parent_task_id, source_task_id, handle, priority \
             FROM tasks WHERE id = ?1 AND status = 'queued'",
            params![task_id.as_str()],
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                    row.get::<_, i64>(6)?,
                ))
            },
        )
        .optional()?;
    let Some((definition_json, title, space_id, parent, source, handle, priority_rank)) = row
    else {
        return Ok(None);
    };
    queued_definition(
        &definition_json,
        &title,
        space_id,
        parent,
        source,
        handle,
        priority_rank,
    )
    .map(Some)
}

/// Claim-order positions of the given Tasks that are currently `queued`.
///
/// Non-queued and missing IDs are absent from the result. The lookup is chunked by
/// [`PARAM_CHUNK`], so a bounded set of changed Tasks costs one statement per chunk.
pub fn queued_positions(
    conn: &Connection,
    task_ids: &[TaskId],
) -> Result<Vec<QueuedCursor>, StoreError> {
    let mut positions = Vec::new();
    for chunk in task_ids.chunks(PARAM_CHUNK) {
        let marks = batch::placeholders(chunk.len());
        let sql = format!(
            "SELECT id, priority, created_at_ms FROM tasks \
             WHERE status = 'queued' AND id IN ({marks})"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(
            rusqlite::params_from_iter(chunk.iter().map(TaskId::as_str)),
            |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)?,
                ))
            },
        )?;
        for row in rows {
            let (raw_id, priority_rank, created_at_ms) = row?;
            if protocol::TaskPriority::from_rank(priority_rank).is_none() {
                return Err(StoreError::corrupt(
                    "stored queued Task priority rank is out of range",
                ));
            }
            positions.push(QueuedCursor {
                priority_rank,
                created_at_ms,
                id: stored_id("tasks.id", raw_id)?,
            });
        }
    }
    Ok(positions)
}

/// One bounded page of the wakeup scan: the Tasks and where a following scan resumes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct QueuedPage {
    pub tasks: Vec<(TaskId, protocol::TaskDefinition)>,
    /// The cursor for the next page; `None` when the queue is exhausted.
    pub next: Option<QueuedCursor>,
}

/// `EXPLAIN QUERY PLAN` for the queued claim/wakeup scan.
///
/// Test-only performance guard: the plan must use `idx_tasks_queued_order` for the
/// `(priority DESC, created_at_ms ASC, id ASC)` order instead of sorting every queued Task.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_queued_scan(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {QUEUED_KEYSET_SQL}"))?;
    let rows = stmt.query_map(params![i64::MAX, i64::MIN, "", i64::MAX], |row| {
        row.get::<_, String>(3)
    })?;
    let mut plan = Vec::new();
    for row in rows {
        plan.push(row?);
    }
    Ok(plan)
}

#[cfg(test)]
mod tests;
