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

/// The one-hop assignment-authorization `EXISTS` (retained for the performance guard).
#[cfg(any(test, feature = "test-support"))]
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
#[cfg(any(test, feature = "test-support"))]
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

/// One-hop related IDs restricted to Spaces the Worker may read.
///
/// Binds `?1` task, `?2` fetch limit, `?3` approved `general` grant (0/1), `?4` Worker.
const RELATED_IDS_FOR_WORKER_SQL: &str = "WITH related(id) AS ( \
     SELECT parent_task_id FROM tasks WHERE id = ?1 AND parent_task_id IS NOT NULL \
     UNION SELECT id FROM tasks WHERE parent_task_id = ?1 \
     UNION SELECT depends_on_task_id FROM task_dependencies WHERE task_id = ?1 \
     UNION SELECT task_id FROM task_dependencies WHERE depends_on_task_id = ?1 \
 ) \
 SELECT t.id FROM tasks t JOIN related r ON r.id = t.id \
 WHERE t.id != ?1 \
   AND ((?3 = 1 AND t.space_id = 'general') \
        OR EXISTS (SELECT 1 FROM space_worker_grants g \
                   JOIN workers w ON w.worker_id = g.worker_id AND w.revoked = 0 \
                   WHERE g.worker_id = ?4 AND g.space_id = t.space_id)) \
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
    if worker.approval == protocol::WorkerApprovalStatus::Approved
        && worker_claimed(conn, worker_id, task_id)?
    {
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
    let mut stmt = conn.prepare(RELATED_IDS_FOR_WORKER_SQL)?;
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

/// Worker-tier `GET /v1/tasks/{id}`: full record for a Space reader or the claiming Worker.
///
/// A Task outside the Worker's boundary yields `None`, which the Hub reports as `404`.
pub fn task_read_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<Option<TaskReadResponse>, StoreError> {
    if !can_read_task(conn, worker_id, task_id)? {
        return Ok(None);
    }
    let row = load_task(conn, task_id)?;
    let (related, related_truncated) = related_summaries(conn, worker_id, task_id)?;
    Ok(Some(TaskReadResponse::Full {
        task: reads::record(conn, &row)?,
        related,
        related_truncated,
    }))
}

/// Worker-tier `GET /v1/tasks/{id}/tree`: anchor to a readable Task and return it plus
/// one-hop readable related summaries. A Task outside the boundary yields `None`.
pub fn task_tree_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<Option<TaskTreeResponse>, StoreError> {
    if !can_read_task(conn, worker_id, task_id)? {
        return Ok(None);
    }
    let row = load_task(conn, task_id)?;
    let (related, related_truncated) = related_summaries(conn, worker_id, task_id)?;
    Ok(Some(TaskTreeResponse {
        root_task_id: row.root_task_id.clone(),
        tasks: vec![reads::record(conn, &row)?],
        related,
        related_truncated,
        truncated: false,
    }))
}

/// Worker-tier `GET /v1/tasks/{id}/eligibility`: readable Task only.
pub fn eligibility_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    online_map: &HashSet<WorkerId>,
    now_ms: i64,
) -> Result<Option<TaskEligibility>, StoreError> {
    if !can_read_task(conn, worker_id, task_id)? {
        return Ok(None);
    }
    crate::eligibility::diagnose(conn, task_id, online_map, now_ms).map(Some)
}

/// Worker-tier `GET /v1/tasks/{id}/activity`: readable Task.
pub fn activity_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    after: Option<u64>,
    limit: usize,
) -> Result<Option<protocol::ActivityPage>, StoreError> {
    if !can_read_task(conn, worker_id, task_id)? {
        return Ok(None);
    }
    activity::read_activity(conn, task_id, after, limit).map(Some)
}

/// Worker-tier Round reads: readable Task.
pub fn rounds_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    after: Option<u32>,
    limit: usize,
) -> Result<Option<protocol::RoundPage>, StoreError> {
    if !can_read_task(conn, worker_id, task_id)? {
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
    if !can_read_task(conn, worker_id, task_id)? {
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
