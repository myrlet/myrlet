//! The Space catalog: authenticated logical Task grouping (`spaces.md`).
//!
//! `general` always exists and cannot be deleted. A Space still referenced by
//! any Task, terminal or not, cannot be deleted. Every change emits one
//! `space.changed` event.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    CreateSpaceRequest, DeleteSpaceResponse, HubEventEnvelope, Space, SpaceChangedPayload, SpaceId,
    SpaceListResponse, SpaceValidationError, TaskDefinition, UpdateSpaceRequest,
};

use crate::error::StoreError;
use crate::events::invalidation;

pub const EVENT_SPACE_CHANGED: &str = "space.changed";
pub const GENERAL_SPACE_ID: &str = "general";

/// The whole catalog, id-ordered.
pub fn list_spaces(conn: &Connection) -> Result<SpaceListResponse, StoreError> {
    let mut stmt =
        conn.prepare("SELECT id, name, created_at_ms, updated_at_ms FROM spaces ORDER BY id ASC")?;
    let rows = stmt.query_map([], |row| {
        Ok(Space {
            id: SpaceId::new(row.get::<_, String>(0)?),
            name: row.get(1)?,
            created_at_ms: row.get(2)?,
            updated_at_ms: row.get(3)?,
        })
    })?;
    let mut spaces = Vec::new();
    for row in rows {
        spaces.push(row?);
    }
    Ok(SpaceListResponse { spaces })
}

pub fn get_space(conn: &Connection, id: &SpaceId) -> Result<Space, StoreError> {
    load_space(conn, id)?.ok_or(StoreError::NotFound)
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
    let exists: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM spaces WHERE id = ?1",
            params![request.id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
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
    let current = load_space(&tx, id)?.ok_or(StoreError::NotFound)?;
    let name = request.name.clone().unwrap_or_else(|| current.name.clone());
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
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM spaces WHERE id = ?1",
            params![def.space_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(StoreError::invalid(format!(
            "spaceId {:?} does not reference an existing Space",
            def.space_id.as_str()
        )));
    }
    Ok(())
}

fn load_space(conn: &Connection, id: &SpaceId) -> Result<Option<Space>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT id, name, created_at_ms, updated_at_ms FROM spaces WHERE id = ?1",
            params![id.as_str()],
            |row| {
                Ok(Space {
                    id: SpaceId::new(row.get::<_, String>(0)?),
                    name: row.get(1)?,
                    created_at_ms: row.get(2)?,
                    updated_at_ms: row.get(3)?,
                })
            },
        )
        .optional()?)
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
    fn the_space_deletion_guard_uses_the_page_index_prefix() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let plan = crate::query_plan::explain(&conn, &format!("EXPLAIN QUERY PLAN {SPACE_IN_USE}"))
            .unwrap()
            .join("\n");
        assert!(
            plan.contains("SEARCH tasks USING COVERING INDEX idx_tasks_space_created"),
            "{plan}"
        );
    }
}
