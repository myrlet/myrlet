//! Per-Space Worker grants: the Hub authorization boundary for Space access.
//!
//! `general` grants `collaborate` to every approved Worker without a stored row. Every
//! other Space is restricted until an Admin writes an explicit grant with one of the two
//! levels (`read`, `collaborate`). A grant is not Worker affinity and does not alter
//! Task ownership or execution; it only controls Space discovery, reads, claims, and live
//! cross-Task collaboration. Every change emits `space.changed` so catalogs refresh.

use crate::error::{stored_id, StoreError};
use crate::events::invalidation;
use crate::space::GENERAL_SPACE_ID;
use crate::workers::{load_worker, WorkerRow};
use protocol::{
    DeleteSpaceGrantResponse, HubEventEnvelope, PutSpaceGrantRequest, SpaceAccessLevel,
    SpaceChangedPayload, SpaceGrant, SpaceGrantListResponse, SpaceId, WorkerApprovalStatus,
    WorkerId,
};
use rusqlite::{params, Connection, OptionalExtension};

const EVENT_SPACE_CHANGED: &str = "space.changed";

pub(crate) fn parse_level(raw: &str) -> Result<SpaceAccessLevel, StoreError> {
    SpaceAccessLevel::parse(raw)
        .ok_or_else(|| StoreError::corrupt(format!("unknown stored Space access level {raw}")))
}

/// Load the Worker grant level if one exists, without applying the `general` default.
fn load_explicit_level(
    conn: &Connection,
    space_id: &SpaceId,
    worker_id: &WorkerId,
) -> Result<Option<(SpaceAccessLevel, i64, i64)>, StoreError> {
    let row: Option<(String, i64, i64)> = conn
        .query_row(
            "SELECT access_level, created_at_ms, updated_at_ms FROM space_worker_grants \
             WHERE space_id = ?1 AND worker_id = ?2",
            params![space_id.as_str(), worker_id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    row.map(|(raw, created, updated)| Ok((parse_level(&raw)?, created, updated)))
        .transpose()
}

/// Whether the Worker has at least `required` access on the Space.
///
/// A revoked Worker has no access. An approved Worker receives `collaborate` on
/// `general`; every other Space requires an explicit grant row. A pending Worker may hold
/// an explicit grant but receives no implicit `general` access.
pub fn has_access(
    conn: &Connection,
    worker_id: &WorkerId,
    space_id: &SpaceId,
    required: SpaceAccessLevel,
) -> Result<bool, StoreError> {
    let worker = match load_worker(conn, worker_id) {
        Ok(worker) => worker,
        Err(StoreError::NotFound) => return Ok(false),
        Err(error) => return Err(error),
    };
    check_access(&worker, space_id, required, || {
        Ok(load_explicit_level(conn, space_id, worker_id)?.map(|(level, _, _)| level))
    })
}

/// Single-row checks and queue projections must apply the same implicit grant and
/// revocation rules. Only interpret an explicit grant when it can affect access.
pub(crate) fn check_access(
    worker: &WorkerRow,
    space_id: &SpaceId,
    required: SpaceAccessLevel,
    explicit: impl FnOnce() -> Result<Option<SpaceAccessLevel>, StoreError>,
) -> Result<bool, StoreError> {
    if worker.revoked {
        return Ok(false);
    }
    let level = if space_id.as_str() == GENERAL_SPACE_ID
        && worker.approval == WorkerApprovalStatus::Approved
    {
        Some(SpaceAccessLevel::Collaborate)
    } else {
        explicit()?
    };
    Ok(level.is_some_and(|level| level.covers(required)))
}

/// Whether the Worker is approved for the implicit `general` grant.
pub fn is_approved(conn: &Connection, worker_id: &WorkerId) -> Result<bool, StoreError> {
    Ok(match load_worker(conn, worker_id) {
        Ok(worker) => !worker.revoked && worker.approval == WorkerApprovalStatus::Approved,
        Err(StoreError::NotFound) => false,
        Err(error) => return Err(error),
    })
}

/// SQL predicate over `space_expr` that restricts rows to Spaces the Worker may read.
///
/// Binds two positional parameters in order: an integer `1`/`0` for approved `general`
/// access and the Worker ID. Callers append those values in the same order as the
/// surrounding query's filters.
pub fn readable_clause(space_expr: &str) -> String {
    readable_clause_with(space_expr, "?", "?")
}

/// The same readable-Space predicate with caller-chosen SQL parameter placeholders.
///
/// Broader queries that already number their own parameters use this to keep one predicate
/// implementation without renumbering the surrounding statement.
pub(crate) fn readable_clause_with(
    space_expr: &str,
    approved_param: &str,
    worker_param: &str,
) -> String {
    format!(
        "(({approved_param} = 1 AND {space_expr} = '{GENERAL_SPACE_ID}') OR EXISTS ( \
             SELECT 1 FROM space_worker_grants g \
             JOIN workers w ON w.worker_id = g.worker_id AND w.revoked = 0 \
             WHERE g.worker_id = {worker_param} AND g.space_id = {space_expr} \
         ))"
    )
}

/// The Spaces a Worker may read, id-ordered. Used by Space discovery.
pub fn list_spaces_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
) -> Result<Vec<SpaceId>, StoreError> {
    let approved = is_approved(conn, worker_id)?;
    let sql = format!(
        "SELECT s.id FROM spaces s WHERE {} ORDER BY s.id ASC",
        readable_clause("s.id")
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params![approved, worker_id.as_str()], |row| {
        row.get::<_, String>(0)
    })?;
    let mut spaces = Vec::new();
    for row in rows {
        spaces.push(SpaceId::new(row?));
    }
    Ok(spaces)
}

/// Worker IDs that hold at least `required` access on one Space.
///
/// Used by the eligibility diagnostic and wakeup scan so they use the same grant boundary
/// as claim admission.
pub fn workers_with_access(
    conn: &Connection,
    space_id: &SpaceId,
    required: SpaceAccessLevel,
) -> Result<std::collections::HashSet<WorkerId>, StoreError> {
    let mut workers = std::collections::HashSet::new();
    if space_id.as_str() == GENERAL_SPACE_ID {
        let mut stmt = conn
            .prepare("SELECT worker_id FROM workers WHERE revoked = 0 AND approval = 'approved'")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        for row in rows {
            workers.insert(stored_id::<WorkerId>("workers.worker_id", row?)?);
        }
    }
    let mut stmt = conn.prepare(
        "SELECT g.worker_id, g.access_level FROM space_worker_grants g \
         JOIN workers w ON w.worker_id = g.worker_id AND w.revoked = 0 \
         WHERE g.space_id = ?1",
    )?;
    let rows = stmt.query_map(params![space_id.as_str()], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (worker, raw) = row?;
        if parse_level(&raw)?.covers(required) {
            workers.insert(stored_id::<WorkerId>(
                "space_worker_grants.worker_id",
                worker,
            )?);
        }
    }
    Ok(workers)
}

/// Whether the Space exists.
fn require_space_exists(conn: &Connection, space_id: &SpaceId) -> Result<(), StoreError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM spaces WHERE id = ?1",
            params![space_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    exists.map(|_| ()).ok_or(StoreError::NotFound)
}

/// Whether the Worker is an active enrolled identity (pending or approved, not revoked).
fn require_grantable_worker(conn: &Connection, worker_id: &WorkerId) -> Result<(), StoreError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM workers WHERE worker_id = ?1 AND revoked = 0",
            params![worker_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    exists.map(|_| ()).ok_or(StoreError::NotFound)
}

/// Explicit grants for one Space, Worker-ID ordered.
pub fn list_grants(
    conn: &Connection,
    space_id: &SpaceId,
) -> Result<SpaceGrantListResponse, StoreError> {
    require_space_exists(conn, space_id)?;
    let mut stmt = conn.prepare(
        "SELECT worker_id, access_level, created_at_ms, updated_at_ms \
         FROM space_worker_grants WHERE space_id = ?1 ORDER BY worker_id ASC",
    )?;
    let rows = stmt.query_map(params![space_id.as_str()], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, i64>(2)?,
            row.get::<_, i64>(3)?,
        ))
    })?;
    let mut grants = Vec::new();
    for row in rows {
        let (worker, raw, created_at_ms, updated_at_ms) = row?;
        grants.push(SpaceGrant {
            space_id: space_id.clone(),
            worker_id: stored_id("space_worker_grants.worker_id", worker)?,
            level: parse_level(&raw)?,
            created_at_ms,
            updated_at_ms,
        });
    }
    Ok(SpaceGrantListResponse {
        space_id: space_id.clone(),
        grants,
    })
}

fn grant_event(space_id: &SpaceId, now_ms: i64) -> Result<HubEventEnvelope, StoreError> {
    Ok(invalidation(
        EVENT_SPACE_CHANGED,
        serde_json::to_value(SpaceChangedPayload {
            id: space_id.clone(),
            removed: false,
        })?,
        now_ms,
    ))
}

/// Create or change one Worker's explicit grant on a non-`general` Space.
///
/// The same level is an idempotent read that writes nothing and emits no event.
pub fn put_grant(
    conn: &mut Connection,
    space_id: &SpaceId,
    worker_id: &WorkerId,
    request: &PutSpaceGrantRequest,
    now_ms: i64,
) -> Result<(SpaceGrant, Option<HubEventEnvelope>), StoreError> {
    if space_id.as_str() == GENERAL_SPACE_ID {
        return Err(StoreError::invalid(
            "general grants collaborate to every approved Worker and cannot be overridden",
        ));
    }
    let tx = conn.transaction()?;
    require_space_exists(&tx, space_id)?;
    require_grantable_worker(&tx, worker_id)?;
    let existing = load_explicit_level(&tx, space_id, worker_id)?;
    if let Some((level, created_at_ms, updated_at_ms)) = existing {
        if level == request.level {
            tx.commit()?;
            return Ok((
                SpaceGrant {
                    space_id: space_id.clone(),
                    worker_id: worker_id.clone(),
                    level,
                    created_at_ms,
                    updated_at_ms,
                },
                None,
            ));
        }
        tx.execute(
            "UPDATE space_worker_grants SET access_level = ?1, updated_at_ms = ?2 \
             WHERE space_id = ?3 AND worker_id = ?4",
            params![
                request.level.as_str(),
                now_ms,
                space_id.as_str(),
                worker_id.as_str()
            ],
        )?;
        let event = grant_event(space_id, now_ms)?;
        tx.commit()?;
        return Ok((
            SpaceGrant {
                space_id: space_id.clone(),
                worker_id: worker_id.clone(),
                level: request.level,
                created_at_ms,
                updated_at_ms: now_ms,
            },
            Some(event),
        ));
    }
    tx.execute(
        "INSERT INTO space_worker_grants \
         (space_id, worker_id, access_level, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![
            space_id.as_str(),
            worker_id.as_str(),
            request.level.as_str(),
            now_ms
        ],
    )?;
    let event = grant_event(space_id, now_ms)?;
    tx.commit()?;
    Ok((
        SpaceGrant {
            space_id: space_id.clone(),
            worker_id: worker_id.clone(),
            level: request.level,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        },
        Some(event),
    ))
}

/// Revoke one explicit grant. No stored grant is `404`.
pub fn delete_grant(
    conn: &mut Connection,
    space_id: &SpaceId,
    worker_id: &WorkerId,
    now_ms: i64,
) -> Result<(DeleteSpaceGrantResponse, HubEventEnvelope), StoreError> {
    if space_id.as_str() == GENERAL_SPACE_ID {
        return Err(StoreError::invalid(
            "general grants collaborate to every approved Worker and cannot be revoked",
        ));
    }
    let tx = conn.transaction()?;
    require_space_exists(&tx, space_id)?;
    let removed = tx.execute(
        "DELETE FROM space_worker_grants WHERE space_id = ?1 AND worker_id = ?2",
        params![space_id.as_str(), worker_id.as_str()],
    )?;
    if removed == 0 {
        return Err(StoreError::NotFound);
    }
    let event = grant_event(space_id, now_ms)?;
    tx.commit()?;
    Ok((
        DeleteSpaceGrantResponse {
            space_id: space_id.clone(),
            worker_id: worker_id.clone(),
            removed: true,
        },
        event,
    ))
}
