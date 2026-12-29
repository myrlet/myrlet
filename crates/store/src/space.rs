//! The Space catalog: authenticated logical Task grouping (`spaces.md`).
//!
//! `general` always exists and cannot be deleted. A Space still referenced by
//! any Task, terminal or not, cannot be deleted. Every change emits one
//! `space.changed` event.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    CreateSpaceRequest, DeleteSpaceResponse, HubEventEnvelope, Space, SpaceChangedPayload, SpaceId,
    SpaceListResponse, SpaceValidationError, TaskDefinition, UpdateSpaceRequest, WorkerId,
};

use crate::error::StoreError;
use crate::events::invalidation;

pub const EVENT_SPACE_CHANGED: &str = "space.changed";
pub const GENERAL_SPACE_ID: &str = "general";

/// The whole catalog, id-ordered.
pub fn list_spaces(conn: &Connection) -> Result<SpaceListResponse, StoreError> {
    let mut stmt =
        conn.prepare("SELECT id, name, created_at_ms, updated_at_ms FROM spaces ORDER BY id ASC")?;
    let spaces = stmt
        .query_map([], space_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(SpaceListResponse { spaces })
}

pub fn get_space(conn: &Connection, id: &SpaceId) -> Result<Space, StoreError> {
    conn.query_row(
        "SELECT id, name, created_at_ms, updated_at_ms FROM spaces WHERE id = ?1",
        [id.as_str()],
        space_row,
    )
    .optional()?
    .ok_or(StoreError::NotFound)
}

/// The Space catalog visible to one Worker, id-ordered.
pub fn list_spaces_for_worker(
    conn: &Connection,
    worker_id: &WorkerId,
) -> Result<SpaceListResponse, StoreError> {
    let approved = crate::grants::is_approved(conn, worker_id)?;
    let sql = format!(
        "SELECT id, name, created_at_ms, updated_at_ms FROM spaces s \
         WHERE {} ORDER BY s.id ASC",
        crate::grants::readable_clause("s.id")
    );
    let mut stmt = conn.prepare(&sql)?;
    let spaces = stmt
        .query_map(params![approved, worker_id.as_str()], space_row)?
        .collect::<rusqlite::Result<_>>()?;
    Ok(SpaceListResponse { spaces })
}

fn space_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Space> {
    Ok(Space {
        id: SpaceId::new(row.get::<_, String>(0)?),
        name: row.get(1)?,
        created_at_ms: row.get(2)?,
        updated_at_ms: row.get(3)?,
    })
}

/// Add one Space; the request is validated here so no caller can bypass it.
pub fn create_space(
    conn: &mut Connection,
    request: &CreateSpaceRequest,
    now_ms: i64,
) -> Result<(Space, HubEventEnvelope), StoreError> {
    request
        .validate()
        .map_err(|error: SpaceValidationError| StoreError::invalid(error.to_string()))?;
    let tx = conn.transaction()?;
    if space_exists(&tx, &request.id)? {
        return Err(StoreError::SpaceExists);
    }
    tx.execute(
        "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?3)",
        params![request.id.as_str(), request.name, now_ms],
    )?;
    let space = Space {
        id: request.id.clone(),
        name: request.name.clone(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    };
    let event = changed_event(&request.id, false, now_ms)?;
    tx.commit()?;
    Ok((space, event))
}

/// Update the display name; an absent field keeps its stored value.
pub fn update_space(
    conn: &mut Connection,
    id: &SpaceId,
    request: &UpdateSpaceRequest,
    now_ms: i64,
) -> Result<(Space, HubEventEnvelope), StoreError> {
    request
        .validate()
        .map_err(|error: SpaceValidationError| StoreError::invalid(error.to_string()))?;
    let tx = conn.transaction()?;
    let current = get_space(&tx, id)?;
    let name = request.name.clone().unwrap_or(current.name);
    tx.execute(
        "UPDATE spaces SET name = ?1, updated_at_ms = ?2 WHERE id = ?3",
        params![name, now_ms, id.as_str()],
    )?;
    let space = Space {
        id: id.clone(),
        name,
        created_at_ms: current.created_at_ms,
        updated_at_ms: now_ms,
    };
    let event = changed_event(id, false, now_ms)?;
    tx.commit()?;
    Ok((space, event))
}

/// Delete one Space. `general` is protected and any referenced Space is in use.
pub fn remove_space(
    conn: &mut Connection,
    id: &SpaceId,
    now_ms: i64,
) -> Result<(DeleteSpaceResponse, HubEventEnvelope), StoreError> {
    if id.as_str() == GENERAL_SPACE_ID {
        return Err(StoreError::SpaceProtected);
    }
    let tx = conn.transaction()?;
    if space_in_use(&tx, id)? {
        return Err(StoreError::SpaceInUse);
    }
    let removed = tx.execute("DELETE FROM spaces WHERE id = ?1", params![id.as_str()])?;
    if removed == 0 {
        return Err(StoreError::NotFound);
    }
    crate::context::remove_space_prompt(&tx, id)?;
    let event = changed_event(id, true, now_ms)?;
    tx.commit()?;
    Ok((
        DeleteSpaceResponse {
            id: id.clone(),
            removed: true,
        },
        event,
    ))
}

/// Reject a Task definition whose `spaceId` names no stored Space.
pub fn require_space(conn: &Connection, def: &TaskDefinition) -> Result<(), StoreError> {
    require_space_id(conn, &def.space_id)
}

pub(crate) fn require_space_id(conn: &Connection, id: &SpaceId) -> Result<(), StoreError> {
    if !space_exists(conn, id)? {
        return Err(StoreError::invalid(format!(
            "spaceId {:?} does not reference an existing Space",
            id.as_str()
        )));
    }
    Ok(())
}

pub(crate) fn space_exists(conn: &Connection, id: &SpaceId) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM spaces WHERE id = ?1)",
        [id.as_str()],
        |row| row.get(0),
    )
}

// Stop at the first Task or Role. Keep evaluating every stored Schedule definition
// so malformed JSON still surfaces as a storage error, even after an earlier match.
const SPACE_IN_USE: &str = "SELECT EXISTS(SELECT 1 FROM tasks WHERE space_id = ?1) \
    + (SELECT COUNT(*) FROM schedules WHERE json_extract(definition_json, '$.spaceId') = ?1) \
    + EXISTS(SELECT 1 FROM roles WHERE space_id = ?1)";

/// A single reference (including a terminal Task) protects the Space.
fn space_in_use(conn: &Connection, id: &SpaceId) -> Result<bool, StoreError> {
    Ok(conn.query_row(SPACE_IN_USE, [id.as_str()], |row| row.get::<_, i64>(0))? > 0)
}

fn changed_event(id: &SpaceId, removed: bool, now_ms: i64) -> Result<HubEventEnvelope, StoreError> {
    Ok(invalidation(
        EVENT_SPACE_CHANGED,
        serde_json::to_value(SpaceChangedPayload {
            id: id.clone(),
            removed,
        })?,
        now_ms,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_space_errors_depend_on_the_operation() {
        let mut conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let missing = SpaceId::new("missing");
        let update = UpdateSpaceRequest {
            name: Some("Missing".into()),
        };
        assert!(matches!(
            get_space(&conn, &missing),
            Err(StoreError::NotFound)
        ));
        assert!(matches!(
            update_space(&mut conn, &missing, &update, 1),
            Err(StoreError::NotFound)
        ));
        assert!(matches!(
            require_space_id(&conn, &missing),
            Err(StoreError::InvalidInput(_))
        ));
    }

    #[test]
    fn the_space_deletion_guard_seeks_all_three_reference_indexes() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let plan = crate::query_plan::explain(&conn, &format!("EXPLAIN QUERY PLAN {SPACE_IN_USE}"))
            .unwrap()
            .join("\n");
        assert!(
            plan.contains("SEARCH tasks USING COVERING INDEX idx_tasks_space_created"),
            "{plan}"
        );
        assert!(
            plan.contains(
                "SEARCH schedules USING COVERING INDEX idx_schedules_definition_space_id"
            ),
            "{plan}"
        );
        assert!(
            plan.contains("SEARCH roles USING COVERING INDEX idx_roles_space_id"),
            "{plan}"
        );
        assert!(
            !plan.contains("SCAN schedules") && !plan.contains("SCAN roles"),
            "{plan}"
        );
    }

    #[test]
    fn malformed_schedule_json_remains_a_storage_error() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        conn.execute_batch(
            "DROP INDEX idx_schedules_definition_space_id;
             INSERT INTO schedules (
                 id, name, definition_json, next_trigger_at_ms, repeat_every_seconds,
                 enabled, created_by_worker_id, created_at_ms, updated_at_ms
             ) VALUES (
                 '0123456789ABCDEF', 'malformed', '{', NULL, NULL, 1, NULL, 0, 0
             );",
        )
        .unwrap();
        let error = space_in_use(&conn, &SpaceId::new("unused")).unwrap_err();
        assert!(error.to_string().contains("malformed JSON"), "{error}");
    }

    #[test]
    fn worker_space_discovery_is_one_catalog_query_regardless_of_space_count() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let worker_id = WorkerId::new("0000000000000001").unwrap();
        conn.execute(
            "INSERT INTO workers \
             (worker_id, token_sha256, revoked, approval, permission_tier, created_at_ms) \
             VALUES (?1, 'hash', 0, 'approved', 'worker', 1)",
            [worker_id.as_str()],
        )
        .unwrap();
        for index in 0..20 {
            let id = format!("space_{index:02}");
            conn.execute(
                "INSERT INTO spaces (id, name, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?1, 1, 1)",
                [&id],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO space_worker_grants \
                 (space_id, worker_id, access_level, created_at_ms, updated_at_ms) \
                 VALUES (?1, ?2, 'read', 1, 1)",
                rusqlite::params![id, worker_id.as_str()],
            )
            .unwrap();
        }

        let (listed, statements) = crate::test_support::count_statements(&conn, |conn| {
            list_spaces_for_worker(conn, &worker_id)
        })
        .unwrap();
        assert_eq!(statements, 2);
        assert_eq!(listed.spaces.len(), 21);
        assert_eq!(listed.spaces[0].id.as_str(), "general");
        assert_eq!(listed.spaces[1].id.as_str(), "space_00");
        assert_eq!(listed.spaces[20].id.as_str(), "space_19");
    }
}
