//! Worker-tier Task visibility: the claimed Task in full plus one-hop related summaries.
//!
//! A Task is assigned to a Worker when that Worker's claim is recorded on it; a claim in
//! any state (including `finished` and `cancelled`) keeps it readable. Related visibility
//! is exactly one hop (direct parent, direct children, declared dependencies, and direct
//! dependents) and never expands recursively. Related Tasks are projected as
//! [`RelatedTaskSummary`] so prompts, inputs, metadata, claim, Progress, Result, Summary,
//! run record, and Activity never leak.

use std::collections::HashSet;

use rusqlite::{params, Connection};

use protocol::{
    RelatedTaskSummary, TaskEligibility, TaskId, TaskReadResponse, TaskTreeResponse, WorkerId,
};

use crate::activity;
use crate::error::StoreError;
use crate::reads::{self, Freshness};
use crate::task_row::load_task;

/// Maximum number of one-hop related Tasks returned with a Worker-scoped read.
pub const MAX_RELATED_SUMMARIES: usize = 200;

/// The one-hop assignment-authorization `EXISTS`.
///
/// It joins the Worker's claims (any Task state) against the requested Task's direct
/// parent, direct children, declared dependencies, and direct dependents. Shared verbatim
/// with [`explain_assignment_lookup`] so a test plans the production statement.
const RELATED_TO_ASSIGNMENT_SQL: &str = "SELECT EXISTS ( \
     SELECT 1 FROM task_claims claimed JOIN tasks t ON t.id = ?2 \
     WHERE claimed.worker_id = ?1 AND ( \
         t.parent_task_id = claimed.task_id \
         OR (SELECT parent_task_id FROM tasks WHERE id = claimed.task_id) = t.id \
         OR EXISTS (SELECT 1 FROM task_dependencies \
                    WHERE task_id = t.id AND depends_on_task_id = claimed.task_id) \
         OR EXISTS (SELECT 1 FROM task_dependencies \
                    WHERE task_id = claimed.task_id AND depends_on_task_id = t.id) \
     ) \
 )";

/// The bounded, deterministically ordered one-hop related-Task page.
///
/// Shared verbatim with [`explain_related_lookup`] so a test plans the production query.
const RELATED_IDS_SQL: &str = "WITH related(id) AS ( \
     SELECT parent_task_id FROM tasks WHERE id = ?1 AND parent_task_id IS NOT NULL \
     UNION SELECT id FROM tasks WHERE parent_task_id = ?1 \
     UNION SELECT depends_on_task_id FROM task_dependencies WHERE task_id = ?1 \
     UNION SELECT task_id FROM task_dependencies WHERE depends_on_task_id = ?1 \
 ) \
 SELECT t.id FROM tasks t JOIN related r ON r.id = t.id \
 WHERE t.id != ?1 \
 ORDER BY t.created_at_ms ASC, t.id ASC \
 LIMIT ?2";

/// Whether the given Worker's claim is recorded on this Task (any state).
pub fn worker_claimed(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<bool, StoreError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM task_claims WHERE task_id = ?1 AND worker_id = ?2",
        params![task_id.as_str(), worker_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Whether `task_id` is a direct relative of a Task this Worker claimed.
fn related_to_assignment(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<bool, StoreError> {
    let visible: i64 = conn.query_row(
        RELATED_TO_ASSIGNMENT_SQL,
        params![worker_id.as_str(), task_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(visible != 0)
}

/// Bounded, deterministically ordered one-hop related-Task IDs for `task_id`.
fn related_ids(
    conn: &Connection,
    task_id: &TaskId,
    limit: usize,
) -> Result<(Vec<TaskId>, bool), StoreError> {
    let fetch = limit.saturating_add(1);
    let mut stmt = conn.prepare(RELATED_IDS_SQL)?;
    let rows = stmt.query_map(
        params![task_id.as_str(), i64::try_from(fetch).unwrap_or(i64::MAX)],
        |row| row.get::<_, String>(0),
    )?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(TaskId::new(row?));
    }
    let truncated = ids.len() > limit;
    ids.truncate(limit);
    Ok((ids, truncated))
}

/// The limited one-hop projection of one related Task.
///
/// This is the batched projection over a single ID: the two paths differ only in how many
/// Tasks they project, never in which fields they project, so a new field or an ordering
/// rule cannot drift between them.
fn related_summary(conn: &Connection, task_id: &TaskId) -> Result<RelatedTaskSummary, StoreError> {
    let mut summaries = reads::related_summaries(conn, std::slice::from_ref(task_id))?;
    summaries
        .pop()
        .ok_or_else(|| StoreError::internal("a related Task has no summary"))
}

/// Bounded related summaries plus their truncation flag.
///
/// The ID set is read first, then every summary is assembled from the same batched
/// dependency lookups the other read models use, so a large relative set does not cost
/// three statements per Task.
fn related_summaries(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<(Vec<RelatedTaskSummary>, bool), StoreError> {
    let (ids, truncated) = related_ids(conn, task_id, MAX_RELATED_SUMMARIES)?;
    Ok((reads::related_summaries(conn, &ids)?, truncated))
}

/// Worker-tier `GET /v1/tasks/{id}`.
///
/// The claimed Task is returned in full with its one-hop relatives. A directly related
/// Task is returned as its limited summary, and its own relatives are never expanded.
/// A Task outside the boundary yields `None`, which the Hub reports as `404`.
pub fn task_read_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    freshness: &Freshness,
) -> Result<Option<TaskReadResponse>, StoreError> {
    if worker_claimed(conn, worker_id, task_id)? {
        let (related, related_truncated) = related_summaries(conn, task_id)?;
        return Ok(Some(TaskReadResponse::Full {
            task: reads::record(conn, &load_task(conn, task_id)?, Some(freshness))?,
            related,
            related_truncated,
        }));
    }
    if !related_to_assignment(conn, worker_id, task_id)? {
        return Ok(None);
    }
    Ok(Some(TaskReadResponse::Related {
        summary: related_summary(conn, task_id)?,
    }))
}

/// Worker-tier `GET /v1/tasks/{id}/tree`: anchor to the claimed Task and return it plus
/// one-hop related summaries. A Task outside the boundary yields `None`.
pub fn task_tree_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    freshness: &Freshness,
) -> Result<Option<TaskTreeResponse>, StoreError> {
    if !worker_claimed(conn, worker_id, task_id)? {
        return Ok(None);
    }
    let row = load_task(conn, task_id)?;
    let (related, related_truncated) = related_summaries(conn, task_id)?;
    Ok(Some(TaskTreeResponse {
        root_task_id: row.root_task_id.clone(),
        tasks: vec![crate::reads::record(conn, &row, Some(freshness))?],
        related,
        related_truncated,
        truncated: false,
    }))
}

/// Worker-tier `GET /v1/tasks/{id}/eligibility`: own Task or directly related Task only.
pub fn eligibility_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    online_map: &HashSet<WorkerId>,
    now_ms: i64,
) -> Result<Option<TaskEligibility>, StoreError> {
    let visible = worker_claimed(conn, worker_id, task_id)?
        || related_to_assignment(conn, worker_id, task_id)?;
    if !visible {
        return Ok(None);
    }
    crate::eligibility::diagnose(conn, task_id, online_map, now_ms).map(Some)
}

/// Worker-tier `GET /v1/tasks/{id}/activity`: the claiming Worker may page its own Task.
pub fn activity_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    after: Option<u64>,
    limit: usize,
    round: Option<u32>,
) -> Result<Option<protocol::ActivityPage>, StoreError> {
    if !worker_claimed(conn, worker_id, task_id)? {
        return Ok(None);
    }
    activity::read_activity(conn, task_id, after, limit, round).map(Some)
}

/// Worker-tier Round reads: only the Task's own Worker may page its Rounds.
pub fn rounds_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    after: Option<u32>,
    limit: usize,
) -> Result<Option<protocol::RoundPage>, StoreError> {
    if !worker_claimed(conn, worker_id, task_id)? {
        return Ok(None);
    }
    crate::rounds::read_rounds(conn, task_id, after, limit).map(Some)
}

/// Worker-tier single-Round read; `None` when the Task is outside the boundary.
pub fn round_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    number: u32,
) -> Result<Option<protocol::RoundDetail>, StoreError> {
    if !worker_claimed(conn, worker_id, task_id)? {
        return Ok(None);
    }
    crate::rounds::read_round_detail(conn, task_id, number).map(Some)
}

/// `EXPLAIN QUERY PLAN` for the bounded related-page query.
///
/// This is a deliberate performance guard, not a production API: `scoped_reads_test` plans
/// the exact SQL the production read executes and asserts the dedicated indexes are used, so
/// an accidental full scan fails CI. It stays behind the `test-support` feature because only
/// integration tests need query-plan strings.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_related_lookup(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<Vec<String>, StoreError> {
    let sql = format!("EXPLAIN QUERY PLAN {RELATED_IDS_SQL}");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![task_id.as_str(), 10i64], |row| {
        row.get::<_, String>(3)
    })?;
    let mut plan = Vec::new();
    for row in rows {
        plan.push(row?);
    }
    Ok(plan)
}

/// `EXPLAIN QUERY PLAN` for the assignment-authorization `EXISTS`.
///
/// Like [`explain_related_lookup`], this is a test-only performance guard: the integration
/// test asserts the production statement uses the claim index instead of scanning one Task.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_assignment_lookup(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<Vec<String>, StoreError> {
    let sql = format!("EXPLAIN QUERY PLAN {RELATED_TO_ASSIGNMENT_SQL}");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![worker_id.as_str(), task_id.as_str()], |row| {
        row.get::<_, String>(3)
    })?;
    let mut plan = Vec::new();
    for row in rows {
        plan.push(row?);
    }
    Ok(plan)
}
