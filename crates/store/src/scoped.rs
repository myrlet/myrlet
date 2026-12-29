//! Worker-tier Task visibility: Space read access plus the claiming Worker's own Task.
//!
//! An approved Worker receives `collaborate` on `general`; other Spaces require an explicit
//! per-Space grant. `read` makes every Task in the Space fully readable (Rounds, Activity,
//! Result, Artifacts, and archive) and discoverable. A claim in any state keeps its own
//! Task readable and reportable even after a grant is revoked, so revocation never strands
//! a claim. Related-task, parent, child, and dependency edges never bypass the Space grant;
//! related summaries are filtered to Spaces the Worker may read.

use std::collections::HashSet;

use rusqlite::{params, Connection};

use protocol::{
    RelatedTaskSummary, SpaceAccessLevel, TaskEligibility, TaskId, TaskReadResponse,
    TaskTreeResponse, WorkerId,
};

use crate::activity;
use crate::error::{stored_id, StoreError};
use crate::grants;
use crate::reads;
use crate::task_row::load_task;

/// Maximum number of one-hop related Tasks returned with a Worker-scoped read.
pub const MAX_RELATED_SUMMARIES: usize = 200;

/// One-hop related IDs restricted to Spaces the Worker may read.
///
/// Binds `?1` task, `?2` fetch limit, `?3` approved `general` grant (0/1), `?4` Worker.
fn related_ids_sql() -> String {
    format!(
        "WITH related(id) AS ( \
             SELECT parent_task_id FROM tasks WHERE id = ?1 AND parent_task_id IS NOT NULL \
             UNION SELECT id FROM tasks WHERE parent_task_id = ?1 \
             UNION SELECT depends_on_task_id FROM task_dependencies WHERE task_id = ?1 \
             UNION SELECT task_id FROM task_dependencies WHERE depends_on_task_id = ?1 \
         ) \
         SELECT t.id FROM tasks t JOIN related r ON r.id = t.id \
         WHERE t.id != ?1 \
           AND {} \
         ORDER BY t.created_at_ms ASC, t.id ASC \
         LIMIT ?2",
        grants::readable_clause_with("t.space_id", "?3", "?4")
    )
}

/// Production claim check, shared verbatim with the query-plan guard.
const WORKER_CLAIMED_SQL: &str =
    "SELECT COUNT(*) FROM task_claims WHERE task_id = ?1 AND worker_id = ?2";

/// Whether the given Worker's claim is recorded on this Task (any state).
pub fn worker_claimed(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<bool, StoreError> {
    let count: i64 = conn.query_row(
        WORKER_CLAIMED_SQL,
        params![task_id.as_str(), worker_id.as_str()],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

/// Whether the Worker may read `task_id`: its own claim in any state, or `read` access on
/// the Task's Space. A missing Task is `false`.
pub(crate) fn can_read_task(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<bool, StoreError> {
    // A revoked or unknown Worker has no read visibility, even through a retained claim.
    let worker = match crate::access::require_active_worker(conn, worker_id) {
        Ok(worker) => worker,
        Err(StoreError::Unauthorized) => return Ok(false),
        Err(error) => return Err(error),
    };
    // A pending re-pairing cannot inherit claim-based read authority from the previous
    // trust decision; ordinary Space grants still apply if an Admin explicitly adds one.
    if crate::access::approved_claimant(conn, &worker, task_id)? {
        return Ok(true);
    }
    let row = match load_task(conn, task_id) {
        Ok(row) => row,
        Err(StoreError::NotFound) => return Ok(false),
        Err(error) => return Err(error),
    };
    grants::has_access(conn, worker_id, &row.space_id, SpaceAccessLevel::Read)
}

/// Bounded, deterministically ordered one-hop related-Task IDs visible to one Worker.
fn related_ids_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    limit: usize,
) -> Result<(Vec<TaskId>, bool), StoreError> {
    let approved = grants::is_approved(conn, worker_id)?;
    let fetch = limit.saturating_add(1);
    let mut stmt = conn.prepare(&related_ids_sql())?;
    let rows = stmt.query_map(
        params![
            task_id.as_str(),
            i64::try_from(fetch).unwrap_or(i64::MAX),
            approved,
            worker_id.as_str()
        ],
        |row| row.get::<_, String>(0),
    )?;
    let mut ids = Vec::new();
    for row in rows {
        ids.push(stored_id::<TaskId>("tasks.id", row?)?);
    }
    let truncated = ids.len() > limit;
    ids.truncate(limit);
    Ok((ids, truncated))
}

/// Bounded related summaries for one Worker, filtered to readable Spaces.
fn related_summaries(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<(Vec<RelatedTaskSummary>, bool), StoreError> {
    let (ids, truncated) = related_ids_for_worker(conn, worker_id, task_id, MAX_RELATED_SUMMARIES)?;
    Ok((reads::related_summaries(conn, &ids)?, truncated))
}

/// Run one Worker-scoped read only when the Task is inside the Worker's boundary.
///
/// A Task outside the boundary, or a missing/revoked Worker, yields `None`, which the Hub
/// reports as `404` without revealing whether the Task exists.
fn visible_read<T>(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    read: impl FnOnce() -> Result<T, StoreError>,
) -> Result<Option<T>, StoreError> {
    if !can_read_task(conn, worker_id, task_id)? {
        return Ok(None);
    }
    read().map(Some)
}

/// Worker-tier `GET /v1/tasks/{id}`: full record for a Space reader or the claiming Worker.
///
/// A Task outside the Worker's boundary yields `None`, which the Hub reports as `404`.
pub fn task_read_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<Option<TaskReadResponse>, StoreError> {
    visible_read(conn, worker_id, task_id, || {
        let row = load_task(conn, task_id)?;
        let (related, related_truncated) = related_summaries(conn, worker_id, task_id)?;
        Ok(TaskReadResponse::Full {
            task: reads::record(conn, &row)?,
            related,
            related_truncated,
        })
    })
}

/// Worker-tier `GET /v1/tasks/{id}/tree`: anchor to a readable Task and return it plus
/// one-hop readable related summaries. A Task outside the boundary yields `None`.
pub fn task_tree_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<Option<TaskTreeResponse>, StoreError> {
    visible_read(conn, worker_id, task_id, || {
        let row = load_task(conn, task_id)?;
        let (related, related_truncated) = related_summaries(conn, worker_id, task_id)?;
        Ok(TaskTreeResponse {
            root_task_id: row.root_task_id.clone(),
            tasks: vec![reads::record(conn, &row)?],
            related,
            related_truncated,
            truncated: false,
        })
    })
}

/// Worker-tier `GET /v1/tasks/{id}/eligibility`: readable Task only.
pub fn eligibility_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    online_map: &HashSet<WorkerId>,
    now_ms: i64,
) -> Result<Option<TaskEligibility>, StoreError> {
    visible_read(conn, worker_id, task_id, || {
        crate::eligibility::diagnose(conn, task_id, online_map, now_ms)
    })
}

/// Worker-tier `GET /v1/tasks/{id}/activity`: readable Task.
pub fn activity_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    after: Option<u64>,
    limit: usize,
) -> Result<Option<protocol::ActivityPage>, StoreError> {
    visible_read(conn, worker_id, task_id, || {
        activity::read_activity(conn, task_id, after, limit)
    })
}

/// Worker-tier Round reads: readable Task.
pub fn rounds_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    after: Option<u32>,
    limit: usize,
) -> Result<Option<protocol::RoundPage>, StoreError> {
    rounds_since_for_worker(conn, worker_id, task_id, after, limit, None)
}

/// Worker-tier Round reads with an optional inclusive `startedAtMs` lower bound.
pub fn rounds_since_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    after: Option<u32>,
    limit: usize,
    since_ms: Option<i64>,
) -> Result<Option<protocol::RoundPage>, StoreError> {
    visible_read(conn, worker_id, task_id, || {
        crate::rounds::read_rounds_since(conn, task_id, after, limit, since_ms)
    })
}

/// Worker-tier single-Round read; `None` when the Task is outside the boundary.
pub fn round_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    number: u32,
) -> Result<Option<protocol::RoundDetail>, StoreError> {
    visible_read(conn, worker_id, task_id, || {
        crate::rounds::read_round_detail(conn, task_id, number)
    })
}

/// `EXPLAIN QUERY PLAN` for the bounded related-page query.
///
/// This is a deliberate performance guard, not a production API: `scoped_reads_test` plans
/// the exact SQL constant the production read executes and asserts the dedicated indexes are
/// used, so an accidental full scan fails CI. It stays behind the `test-support` feature
/// because only integration tests need query-plan strings.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_related_lookup(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<Vec<String>, StoreError> {
    let approved = grants::is_approved(conn, worker_id)?;
    let sql = format!("EXPLAIN QUERY PLAN {}", related_ids_sql());
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        params![task_id.as_str(), 10i64, approved, worker_id.as_str()],
        |row| row.get::<_, String>(3),
    )?;
    let mut plan = Vec::new();
    for row in rows {
        plan.push(row?);
    }
    Ok(plan)
}

/// `EXPLAIN QUERY PLAN` for the production claim-authorization lookup.
///
/// Like [`explain_related_lookup`], this is a test-only performance guard planning the exact
/// production [`WORKER_CLAIMED_SQL`] statement.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_assignment_lookup(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<Vec<String>, StoreError> {
    let sql = format!("EXPLAIN QUERY PLAN {WORKER_CLAIMED_SQL}");
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![task_id.as_str(), worker_id.as_str()], |row| {
        row.get::<_, String>(3)
    })?;
    let mut plan = Vec::new();
    for row in rows {
        plan.push(row?);
    }
    Ok(plan)
}
