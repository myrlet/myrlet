//! Bounded queued-Task scans: the shared claim-order keyset, queued definition reads, and
//! wakeup pages.
//!
//! The claimable scan in [`super::claimable`] and the wakeup scan here page over the same
//! deterministic order — `(priority DESC, created_at_ms ASC, id ASC)` — and resume strictly
//! after a cursor. The SQL keeps that ordering in `idx_tasks_queued_order` without a
//! temporary B-tree sort.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{TaskDefinition, TaskId, TaskPriority};

use crate::error::{stored_id, StoreError};
use crate::reads::PARAM_CHUNK;

// Split the mixed-direction cursor into two disjoint index ranges. A single OR
// makes SQLite walk the already delivered prefix of the current priority.
// Inline the projection so both branches can seek in idx_tasks_queued_order.

/// One page of queued Tasks for wakeup scheduling; no Worker grant projection.
const QUEUED_SCAN_SQL: &str = "WITH queued AS NOT MATERIALIZED ( \
     SELECT id, created_at_ms, definition_json, title, space_id, \
     parent_task_id, source_task_id, handle, priority \
     FROM tasks WHERE status = 'queued') \
     SELECT * FROM queued WHERE priority = ?1 AND (created_at_ms, id) > (?2, ?3) \
     UNION ALL SELECT * FROM queued WHERE priority < ?1 \
     ORDER BY priority DESC, created_at_ms ASC, id ASC LIMIT ?4";

/// One page of claim candidate rows, projecting the explicit in-Space grant level by key.
const QUEUED_CLAIM_SCAN_SQL: &str = "WITH queued AS NOT MATERIALIZED ( \
     SELECT id, created_at_ms, definition_json, title, space_id, \
     parent_task_id, source_task_id, handle, priority, \
     (SELECT access_level FROM space_worker_grants g \
      WHERE g.worker_id = ?5 AND g.space_id = tasks.space_id) AS grant_level \
     FROM tasks WHERE status = 'queued') \
     SELECT * FROM queued WHERE priority = ?1 AND (created_at_ms, id) > (?2, ?3) \
     UNION ALL SELECT * FROM queued WHERE priority < ?1 \
     ORDER BY priority DESC, created_at_ms ASC, id ASC LIMIT ?4";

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
pub(super) fn queued_keyset_sql(with_grant: bool) -> &'static str {
    // Project rather than filter: even an inaccessible Task must still advance the
    // cursor and propagate a malformed definition. Wakeup needs no Worker grant.
    if with_grant {
        QUEUED_CLAIM_SCAN_SQL
    } else {
        QUEUED_SCAN_SQL
    }
}

/// Bounds for [`queued_keyset_sql`]; an empty cursor starts before every queued Task.
pub(super) fn queued_keyset_bounds(after: Option<&QueuedCursor>) -> (i64, i64, &str) {
    after.map_or((i64::MAX, i64::MIN, ""), |cursor| {
        (
            cursor.priority_rank,
            cursor.created_at_ms,
            cursor.id.as_str(),
        )
    })
}

type RawQueuedDefinition = (
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    Option<String>,
    i64,
);

/// Read one queued definition, leaving the optional grant to the claim scan.
pub(super) fn queued_row(
    row: &rusqlite::Row<'_>,
) -> rusqlite::Result<(String, i64, RawQueuedDefinition)> {
    let id = row.get(0)?;
    let created_at_ms = row.get(1)?;
    let definition = (
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
    );
    Ok((id, created_at_ms, definition))
}

pub(super) fn decode_queued_row(
    (id, created_at_ms, raw): (String, i64, RawQueuedDefinition),
) -> Result<(QueuedCursor, TaskDefinition), StoreError> {
    let id = stored_id("tasks.id", id)?;
    let (.., priority_rank) = raw;
    let definition = queued_definition(raw)?;
    Ok((
        QueuedCursor {
            priority_rank,
            created_at_ms,
            id,
        },
        definition,
    ))
}

/// Rebuild one queued Task's definition from the stored payload and its dedicated columns.
fn queued_definition(
    (raw, title, space_id, parent_task_id, source_task_id, handle, priority_rank): RawQueuedDefinition,
) -> Result<TaskDefinition, StoreError> {
    let priority = TaskPriority::from_rank(priority_rank)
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
        &raw,
        &title,
        &space_id,
        handle.as_ref(),
        priority,
        parent_task_id.as_ref(),
        source_task_id.as_ref(),
    )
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
    let mut stmt = conn.prepare(queued_keyset_sql(false))?;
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
        queued_row,
    )?;
    let mut page = Vec::new();
    for row in rows {
        page.push(decode_queued_row(row?)?);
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
) -> Result<Option<TaskDefinition>, StoreError> {
    let row = conn
        .query_row(
            "SELECT definition_json, title, space_id, parent_task_id, source_task_id, handle, priority \
             FROM tasks WHERE id = ?1 AND status = 'queued'",
            params![task_id.as_str()],
            |row| row.try_into(),
        )
        .optional()?;
    row.map(queued_definition).transpose()
}

fn queued_positions_sql(count: usize) -> String {
    format!(
        "SELECT id, priority, created_at_ms FROM tasks \
         WHERE status = 'queued' AND id IN ({}) ORDER BY id ASC",
        crate::reads::placeholders(count)
    )
}

/// Claim-order positions of the given Tasks that are currently `queued`.
///
/// Non-queued and missing IDs are absent from the result. The lookup is chunked by
/// [`crate::reads::PARAM_CHUNK`], so a bounded set of changed Tasks costs one statement per
/// chunk. Rows come back ordered by Task ID, so callers get deterministic output without an
/// extra sort.
pub fn queued_positions(
    conn: &Connection,
    task_ids: &[TaskId],
) -> Result<Vec<QueuedCursor>, StoreError> {
    let mut positions = Vec::new();
    for chunk in task_ids.chunks(PARAM_CHUNK) {
        let mut stmt = conn.prepare(&queued_positions_sql(chunk.len()))?;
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
            if TaskPriority::from_rank(priority_rank).is_none() {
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
    pub tasks: Vec<(TaskId, TaskDefinition)>,
    /// The cursor for the next page; `None` when the queue is exhausted.
    pub next: Option<QueuedCursor>,
}

/// `EXPLAIN QUERY PLAN` for the queued claim/wakeup scan.
///
/// Test-only performance guard: the plan must use `idx_tasks_queued_order` for the
/// `(priority DESC, created_at_ms ASC, id ASC)` order instead of sorting every queued Task.
/// `EXPLAIN QUERY PLAN` for the queued-position lookup.
#[cfg(test)]
pub(super) fn explain_queued_positions(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(
        conn,
        &format!("EXPLAIN QUERY PLAN {}", queued_positions_sql(1)),
    )
}

#[cfg(any(test, feature = "test-support"))]
pub fn explain_queued_scan(conn: &Connection) -> Result<Vec<String>, StoreError> {
    let mut stmt = conn.prepare(&format!("EXPLAIN QUERY PLAN {}", queued_keyset_sql(false)))?;
    let rows = stmt.query_map(params![i64::MAX, i64::MIN, "", i64::MAX], |row| {
        row.get::<_, String>(3)
    })?;
    let mut plan = Vec::new();
    for row in rows {
        plan.push(row?);
    }
    Ok(plan)
}
