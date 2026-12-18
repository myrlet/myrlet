//! The Admin-managed capability list (`authorization.md#capability-list`).
//!
//! A capability names an environment constraint a Harness cannot remove by itself. Tasks
//! may require a listed name and Workers may report one; every change emits one
//! `capability.changed` event.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    Capability, CapabilityChangedPayload, CapabilityListResponse, CreateCapabilityRequest,
    CreateCapabilityResponse, HubEventEnvelope, RemoveCapabilityResponse,
};

use crate::error::StoreError;
use crate::events::invalidation;

pub const EVENT_CAPABILITY_CHANGED: &str = "capability.changed";

/// The whole list, name-ordered.
pub fn list_capabilities(conn: &Connection) -> Result<CapabilityListResponse, StoreError> {
    let mut stmt = conn
        .prepare("SELECT name, description, created_at_ms FROM capabilities ORDER BY name ASC")?;
    let rows = stmt.query_map([], |row| {
        Ok(Capability {
            name: row.get(0)?,
            description: row.get(1)?,
            created_at_ms: row.get(2)?,
        })
    })?;
    let mut capabilities = Vec::new();
    for row in rows {
        capabilities.push(row?);
    }
    Ok(CapabilityListResponse { capabilities })
}

/// Add one capability; a duplicate name is a conflict.
pub fn add_capability(
    conn: &mut Connection,
    request: &CreateCapabilityRequest,
    now_ms: i64,
) -> Result<(CreateCapabilityResponse, HubEventEnvelope), StoreError> {
    request
        .validate()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    let tx = conn.transaction()?;
    let exists: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM capabilities WHERE name = ?1",
            params![request.name],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Err(StoreError::CapabilityExists);
    }
    tx.execute(
        "INSERT INTO capabilities (name, description, created_at_ms) VALUES (?1, ?2, ?3)",
        params![request.name, request.description, now_ms],
    )?;
    let capability = Capability {
        name: request.name.clone(),
        description: request.description.clone(),
        created_at_ms: now_ms,
    };
    let event = changed_event(&request.name, false, now_ms)?;
    tx.commit()?;
    Ok((CreateCapabilityResponse { capability }, event))
}

/// Remove one capability; refused while any non-terminal Task requires it.
pub fn remove_capability(
    conn: &mut Connection,
    name: &str,
    now_ms: i64,
) -> Result<(RemoveCapabilityResponse, HubEventEnvelope), StoreError> {
    let tx = conn.transaction()?;
    // A non-terminal Task may still require the name, so removal must not orphan it.
    if capability_in_use(&tx, name)? {
        return Err(StoreError::CapabilityInUse);
    }
    let removed = tx.execute("DELETE FROM capabilities WHERE name = ?1", params![name])?;
    if removed == 0 {
        return Err(StoreError::NotFound);
    }
    let event = changed_event(name, true, now_ms)?;
    tx.commit()?;
    Ok((
        RemoveCapabilityResponse {
            name: name.to_string(),
            removed: true,
        },
        event,
    ))
}

/// Whether any non-terminal Task lists `name` in `requiredCapabilities`.
///
/// Task definitions are stored as JSON, so the check reads them through SQLite's JSON
/// functions rather than deserializing every Task.
fn capability_in_use(conn: &Connection, name: &str) -> Result<bool, StoreError> {
    let in_use: bool = conn.query_row(
        "SELECT EXISTS ( \
             SELECT 1 FROM tasks \
             WHERE status NOT IN ('finished', 'failed', 'cancelled') \
             AND EXISTS ( \
                 SELECT 1 FROM json_each(tasks.definition_json, '$.routing.requiredCapabilities') \
                 WHERE json_each.value = ?1 \
             ) \
         ) OR EXISTS ( \
             SELECT 1 FROM schedules \
             WHERE EXISTS ( \
                 SELECT 1 FROM json_each(schedules.definition_json, '$.routing.requiredCapabilities') \
                 WHERE json_each.value = ?1 \
             ) \
         )",
        params![name],
        |row| row.get(0),
    )?;
    Ok(in_use)
}

fn changed_event(name: &str, removed: bool, now_ms: i64) -> Result<HubEventEnvelope, StoreError> {
    Ok(invalidation(
        EVENT_CAPABILITY_CHANGED,
        serde_json::to_value(CapabilityChangedPayload {
            name: name.to_string(),
            removed,
        })?,
        now_ms,
    ))
}

/// Reject `requiredCapabilities` entries that are absent from the Hub list.
pub fn validate_required_capabilities(
    conn: &Connection,
    def: &protocol::TaskDefinition,
) -> Result<(), StoreError> {
    for required in &def.routing.required_capabilities {
        let listed: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM capabilities WHERE name = ?1",
                params![required],
                |row| row.get(0),
            )
            .optional()?;
        if listed.is_none() {
            return Err(StoreError::invalid(format!(
                "requiredCapabilities entry {required:?} is not a listed capability"
            )));
        }
    }
    Ok(())
}
