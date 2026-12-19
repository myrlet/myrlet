//! Static Role (Task Blueprint) persistence and submit-time resolution.
//!
//! A Role is a stored template only. Resolving one at submit time copies its values into an
//! ordinary Task definition, so later Role edits or deletion never mutate existing Tasks.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    is_named_prompt_key, DeleteRoleResponse, PutRoleRequest, RoleDefinition, RoleListResponse,
    RoleName, RoleRecord, TaskDefinition,
};

use crate::error::StoreError;

const COLUMNS: &str = "name, description, prompt_key, space_id, priority, tags_json, \
                       routing_json, execution_json, created_at_ms, updated_at_ms";

fn decode_json<T: serde::de::DeserializeOwned>(
    column: usize,
    raw: &str,
    message: &str,
) -> rusqlite::Result<T> {
    serde_json::from_str(raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{message}: {error}"),
            )),
        )
    })
}

fn parse_role_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RoleRecord> {
    let raw_name: String = row.get(0)?;
    let name = RoleName::new(&raw_name).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("stored role name is invalid: {error}"),
            )),
        )
    })?;
    let tags_json: String = row.get(5)?;
    let routing_json: String = row.get(6)?;
    let execution_json: String = row.get(7)?;
    let tags = decode_json(5, &tags_json, "stored role tags are unreadable")?;
    let routing = decode_json(6, &routing_json, "stored role routing are unreadable")?;
    let execution = decode_json(7, &execution_json, "stored role execution is unreadable")?;
    let priority_rank: i64 = row.get(4)?;
    let priority = protocol::TaskPriority::from_rank(priority_rank).ok_or_else(|| {
        rusqlite::Error::FromSqlConversionFailure(
            4,
            rusqlite::types::Type::Integer,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("stored role priority rank {priority_rank} is out of range"),
            )),
        )
    })?;
    Ok(RoleRecord {
        name,
        description: row.get(1)?,
        prompt_key: row.get(2)?,
        space_id: row.get::<_, Option<String>>(3)?.map(protocol::SpaceId::new),
        priority,
        tags,
        routing,
        execution,
        created_at_ms: row.get(8)?,
        updated_at_ms: row.get(9)?,
    })
}

fn load_role(conn: &Connection, name: &RoleName) -> Result<Option<RoleRecord>, StoreError> {
    Ok(conn
        .query_row(
            &format!("SELECT {COLUMNS} FROM roles WHERE name = ?1"),
            params![name.as_str()],
            parse_role_row,
        )
        .optional()?)
}

/// All Roles, name-ordered.
pub fn list_roles(conn: &Connection) -> Result<RoleListResponse, StoreError> {
    let mut stmt = conn.prepare(&format!("SELECT {COLUMNS} FROM roles ORDER BY name ASC"))?;
    let rows = stmt.query_map([], parse_role_row)?;
    let mut roles = Vec::new();
    for row in rows {
        roles.push(row?);
    }
    Ok(RoleListResponse { roles })
}

/// One Role by canonical name.
pub fn get_role(conn: &Connection, name: &RoleName) -> Result<RoleRecord, StoreError> {
    load_role(conn, name)?.ok_or(StoreError::NotFound)
}

/// Create or replace one Role. The path name is canonical; an optional body name must match.
pub fn put_role(
    conn: &mut Connection,
    name: &RoleName,
    request: &PutRoleRequest,
    now_ms: i64,
) -> Result<RoleRecord, StoreError> {
    let definition = request
        .definition_for(name)
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let tx = conn.transaction()?;
    validate_role_targets(&tx, &definition)?;
    let created_at_ms = tx
        .query_row(
            "SELECT created_at_ms FROM roles WHERE name = ?1",
            params![name.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(now_ms);
    tx.execute(
        "INSERT INTO roles (name, description, prompt_key, space_id, priority, tags_json, \
         routing_json, execution_json, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10) \
         ON CONFLICT(name) DO UPDATE SET description = excluded.description, \
         prompt_key = excluded.prompt_key, space_id = excluded.space_id, \
         priority = excluded.priority, \
         tags_json = excluded.tags_json, routing_json = excluded.routing_json, \
         execution_json = excluded.execution_json, updated_at_ms = excluded.updated_at_ms",
        params![
            definition.name.as_str(),
            definition.description,
            definition.prompt_key,
            definition.space_id.as_ref().map(protocol::SpaceId::as_str),
            definition.priority.rank(),
            serde_json::to_string(&definition.tags)?,
            serde_json::to_string(&definition.routing)?,
            serde_json::to_string(&definition.execution)?,
            created_at_ms,
            now_ms,
        ],
    )?;
    let record = load_role(&tx, name)?.ok_or(StoreError::NotFound)?;
    tx.commit()?;
    Ok(record)
}

/// Delete one Role by canonical name.
pub fn delete_role(
    conn: &mut Connection,
    name: &RoleName,
) -> Result<DeleteRoleResponse, StoreError> {
    let removed = conn.execute("DELETE FROM roles WHERE name = ?1", params![name.as_str()])?;
    if removed == 0 {
        return Err(StoreError::NotFound);
    }
    Ok(DeleteRoleResponse {
        name: name.clone(),
        removed: true,
    })
}

/// Verify Role references that depend on other stored resources.
fn validate_role_targets(conn: &Connection, definition: &RoleDefinition) -> Result<(), StoreError> {
    if let Some(key) = &definition.prompt_key {
        if !is_named_prompt_key(key) {
            return Err(StoreError::invalid(
                "promptKey must reference an independent named Prompt",
            ));
        }
        let exists: Option<i64> = conn
            .query_row("SELECT 1 FROM prompts WHERE id = ?1", params![key], |row| {
                row.get(0)
            })
            .optional()?;
        if exists.is_none() {
            return Err(StoreError::invalid(format!(
                "promptKey {key:?} does not reference an existing Named Prompt"
            )));
        }
    }
    if let Some(space_id) = &definition.space_id {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM spaces WHERE id = ?1",
                params![space_id.as_str()],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(StoreError::invalid(format!(
                "spaceId {:?} does not reference an existing Space",
                space_id.as_str()
            )));
        }
    }
    Ok(())
}

/// Resolve a submitted Task definition against its optional Role.
///
/// Omitted fields inherit Role defaults, default tags merge with `role:<name>`, and a
/// referenced Named Prompt composes with the Task's own prompt. The result is an ordinary
/// immutable Task snapshot; no background reconciler exists.
pub fn resolve_submit_definition<R: Clone>(
    conn: &Connection,
    def: &TaskDefinition<R>,
) -> Result<TaskDefinition<R>, StoreError> {
    let Some(role_name) = &def.role else {
        return Ok(def.clone());
    };
    let role = load_role(conn, role_name)?.ok_or_else(|| {
        StoreError::invalid(format!(
            "role {role_name:?} does not reference an existing Role"
        ))
    })?;
    let named_prompt = match &role.prompt_key {
        Some(key) => {
            if !is_named_prompt_key(key) {
                return Err(StoreError::invalid(format!(
                    "role promptKey {key:?} is not a valid Named Prompt key"
                )));
            }
            let text: Option<String> = conn
                .query_row(
                    "SELECT text FROM prompts WHERE id = ?1",
                    params![key],
                    |row| row.get(0),
                )
                .optional()?;
            Some(text.ok_or_else(|| {
                StoreError::invalid(format!(
                    "role promptKey {key:?} does not reference an existing Named Prompt"
                ))
            })?)
        }
        None => None,
    };

    let mut out = def.clone();
    if !def.presence.space_id {
        if let Some(space_id) = &role.space_id {
            out.space_id = space_id.clone();
        }
    }
    if !def.presence.priority {
        out.priority = role.priority;
    }
    if !def.presence.routing_required_capabilities {
        out.routing.required_capabilities = role.routing.required_capabilities.clone();
    }
    if !def.presence.routing_preferred_worker_id {
        out.routing.preferred_worker_id = role.routing.preferred_worker_id.clone();
    }
    if !def.presence.routing_preferred_executor_kind {
        out.routing.preferred_executor_kind = role.routing.preferred_executor_kind;
    }
    if !def.presence.routing_preferred_executor_name {
        out.routing.preferred_executor_name = role.routing.preferred_executor_name.clone();
    }
    if !def.presence.execution_preferred_model {
        out.execution.preferred_model = role.execution.preferred_model.clone();
    }
    if !def.presence.execution_timeout_seconds {
        out.execution.timeout_seconds = role.execution.timeout_seconds;
    }
    if !def.presence.execution_completion_policy {
        out.execution.completion_policy = role.execution.completion_policy;
    }
    if !def.presence.execution_parameters {
        out.execution.parameters = role.execution.parameters.clone();
    }
    for tag in &role.tags {
        if !out.tags.contains(tag) {
            out.tags.push(tag.clone());
        }
    }
    let role_tag = format!("role:{}", role.name);
    if !out.tags.contains(&role_tag) {
        out.tags.push(role_tag);
    }
    out.presence = protocol::TaskDefinitionPresence::all_present();
    if let Some(prompt) = named_prompt {
        if out.prompt.trim().is_empty() {
            out.prompt = prompt;
        } else {
            out.prompt = format!("{prompt}\n\n{}", out.prompt);
        }
    }
    Ok(out)
}
