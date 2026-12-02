//! The Workspace catalog: authenticated logical Task grouping with prompts
//! (`workspaces.md`).
//!
//! `general` always exists and cannot be deleted. A Workspace still referenced by
//! any Task, terminal or not, cannot be deleted. Every change emits one
//! `workspace.changed` event.

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    CreateWorkspaceRequest, DeleteWorkspaceResponse, HubEventEnvelope, TaskDefinition,
    UpdateWorkspaceRequest, Workspace, WorkspaceChangedPayload, WorkspaceId, WorkspaceListResponse,
    WorkspaceValidationError,
};

use crate::error::StoreError;
use crate::events::insert_event;

pub const EVENT_WORKSPACE_CHANGED: &str = "workspace.changed";
pub const GENERAL_WORKSPACE_ID: &str = "general";

/// The whole catalog, id-ordered.
pub fn list_workspaces(conn: &Connection) -> Result<WorkspaceListResponse, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, name, prompt, created_at_ms, updated_at_ms FROM workspaces ORDER BY id ASC",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(Workspace {
            id: WorkspaceId::new(row.get::<_, String>(0)?),
            name: row.get(1)?,
            prompt: row.get(2)?,
            created_at_ms: row.get(3)?,
            updated_at_ms: row.get(4)?,
        })
    })?;
    let mut workspaces = Vec::new();
    for row in rows {
        workspaces.push(row?);
    }
    Ok(WorkspaceListResponse { workspaces })
}

pub fn get_workspace(conn: &Connection, id: &WorkspaceId) -> Result<Workspace, StoreError> {
    load_workspace(conn, id)?.ok_or(StoreError::NotFound)
}

/// Add one Workspace; the request is validated here so no caller can bypass it.
pub fn create_workspace(
    conn: &mut Connection,
    request: &CreateWorkspaceRequest,
    now_ms: i64,
) -> Result<(Workspace, HubEventEnvelope), StoreError> {
    request
        .validate()
        .map_err(|error: WorkspaceValidationError| StoreError::invalid(error.to_string()))?;
    let tx = conn.transaction()?;
    let exists: Option<i64> = tx
        .query_row(
            "SELECT 1 FROM workspaces WHERE id = ?1",
            params![request.id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_some() {
        return Err(StoreError::WorkspaceExists);
    }
    tx.execute(
        "INSERT INTO workspaces (id, name, prompt, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?4)",
        params![request.id.as_str(), request.name, request.prompt, now_ms],
    )?;
    let workspace = Workspace {
        id: request.id.clone(),
        name: request.name.clone(),
        prompt: request.prompt.clone(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
    };
    let event = changed_event(&tx, &request.id, false, now_ms)?;
    tx.commit()?;
    Ok((workspace, event))
}

/// Update the display name and/or prompt; an absent field keeps its stored value.
pub fn update_workspace(
    conn: &mut Connection,
    id: &WorkspaceId,
    request: &UpdateWorkspaceRequest,
    now_ms: i64,
) -> Result<(Workspace, HubEventEnvelope), StoreError> {
    request
        .validate()
        .map_err(|error: WorkspaceValidationError| StoreError::invalid(error.to_string()))?;
    let tx = conn.transaction()?;
    let current = load_workspace(&tx, id)?.ok_or(StoreError::NotFound)?;
    let name = request.name.clone().unwrap_or_else(|| current.name.clone());
    let prompt = match &request.prompt {
        Some(value) => value.clone(),
        None => current.prompt.clone(),
    };
    tx.execute(
        "UPDATE workspaces SET name = ?1, prompt = ?2, updated_at_ms = ?3 WHERE id = ?4",
        params![name, prompt, now_ms, id.as_str()],
    )?;
    let workspace = Workspace {
        id: id.clone(),
        name,
        prompt,
        created_at_ms: current.created_at_ms,
        updated_at_ms: now_ms,
    };
    let event = changed_event(&tx, id, false, now_ms)?;
    tx.commit()?;
    Ok((workspace, event))
}

/// Delete one Workspace. `general` is protected and any referenced Workspace is in use.
pub fn remove_workspace(
    conn: &mut Connection,
    id: &WorkspaceId,
    now_ms: i64,
) -> Result<(DeleteWorkspaceResponse, HubEventEnvelope), StoreError> {
    if id.as_str() == GENERAL_WORKSPACE_ID {
        return Err(StoreError::WorkspaceProtected);
    }
    let tx = conn.transaction()?;
    if workspace_in_use(&tx, id)? {
        return Err(StoreError::WorkspaceInUse);
    }
    let removed = tx.execute("DELETE FROM workspaces WHERE id = ?1", params![id.as_str()])?;
    if removed == 0 {
        return Err(StoreError::NotFound);
    }
    let event = changed_event(&tx, id, true, now_ms)?;
    tx.commit()?;
    Ok((
        DeleteWorkspaceResponse {
            id: id.clone(),
            removed: true,
        },
        event,
    ))
}

/// Reject a Task definition whose `workspaceId` names no stored Workspace.
pub fn require_workspace(conn: &Connection, def: &TaskDefinition) -> Result<(), StoreError> {
    let exists: Option<i64> = conn
        .query_row(
            "SELECT 1 FROM workspaces WHERE id = ?1",
            params![def.workspace_id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    if exists.is_none() {
        return Err(StoreError::invalid(format!(
            "workspaceId {:?} does not reference an existing Workspace",
            def.workspace_id.as_str()
        )));
    }
    Ok(())
}

/// The applicable prompt delivered only to the claiming Worker.
pub fn workspace_prompt(conn: &Connection, id: &WorkspaceId) -> Result<Option<String>, StoreError> {
    let prompt: Option<Option<String>> = conn
        .query_row(
            "SELECT prompt FROM workspaces WHERE id = ?1",
            params![id.as_str()],
            |row| row.get(0),
        )
        .optional()?;
    prompt.ok_or(StoreError::NotFound)
}

fn load_workspace(conn: &Connection, id: &WorkspaceId) -> Result<Option<Workspace>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT id, name, prompt, created_at_ms, updated_at_ms FROM workspaces WHERE id = ?1",
            params![id.as_str()],
            |row| {
                Ok(Workspace {
                    id: WorkspaceId::new(row.get::<_, String>(0)?),
                    name: row.get(1)?,
                    prompt: row.get(2)?,
                    created_at_ms: row.get(3)?,
                    updated_at_ms: row.get(4)?,
                })
            },
        )
        .optional()?)
}

/// Whether any Task, terminal included, still references `id`.
fn workspace_in_use(conn: &Connection, id: &WorkspaceId) -> Result<bool, StoreError> {
    let count: i64 = conn.query_row(
        "SELECT COUNT(*) FROM tasks WHERE workspace_id = ?1",
        params![id.as_str()],
        |row| row.get(0),
    )?;
    Ok(count > 0)
}

fn changed_event(
    tx: &rusqlite::Transaction<'_>,
    id: &WorkspaceId,
    removed: bool,
    now_ms: i64,
) -> Result<HubEventEnvelope, StoreError> {
    insert_event(
        tx,
        EVENT_WORKSPACE_CHANGED,
        &serde_json::to_value(WorkspaceChangedPayload {
            id: id.clone(),
            removed,
        })?,
        now_ms,
    )
}
