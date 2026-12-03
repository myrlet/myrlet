//! Scope bindings: ordered prompt names and a skill name set per Hub, Workspace, Worker.

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    parse_binding_scope, unique_binding_names, Binding, BindingScope, ContextValidationError,
    SetBindingsRequest,
};

use crate::context::catalog::{prompt_names_exist, skill_names_exist};
use crate::error::StoreError;

/// Replace both binding lists at one scope after validating scope, names, and references.
pub fn set_bindings(
    conn: &mut Connection,
    scope: &str,
    request: &SetBindingsRequest,
    now_ms: i64,
) -> Result<Binding, StoreError> {
    let parsed = parse_binding_scope(scope).map_err(validation)?;
    unique_binding_names(&request.prompts).map_err(validation)?;
    unique_binding_names(&request.skills).map_err(validation)?;
    let tx = conn.transaction()?;
    match &parsed {
        BindingScope::Hub => {}
        BindingScope::Workspace(id) => {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM workspaces WHERE id = ?1",
                    params![id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StoreError::NotFound);
            }
        }
        BindingScope::Worker(id) => {
            let exists: Option<i64> = tx
                .query_row(
                    "SELECT 1 FROM workers WHERE worker_id = ?1",
                    params![id.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            if exists.is_none() {
                return Err(StoreError::NotFound);
            }
        }
    }
    prompt_names_exist(&tx, &request.prompts)?;
    skill_names_exist(&tx, &request.skills)?;
    let canonical = parsed.as_str();
    tx.execute(
        "INSERT INTO context_bindings (scope, prompts_json, skills_json, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4) ON CONFLICT(scope) DO UPDATE SET \
         prompts_json = excluded.prompts_json, skills_json = excluded.skills_json, \
         updated_at_ms = excluded.updated_at_ms",
        params![
            canonical,
            serde_json::to_string(&request.prompts)?,
            serde_json::to_string(&request.skills)?,
            now_ms
        ],
    )?;
    tx.commit()?;
    Ok(Binding {
        scope: canonical,
        prompts: request.prompts.clone(),
        skills: request.skills.clone(),
    })
}

/// Read one scope binding; a valid scope with no stored row is empty, not a missing resource.
pub fn get_bindings(conn: &Connection, scope: &str) -> Result<Binding, StoreError> {
    let parsed = parse_binding_scope(scope).map_err(validation)?;
    let canonical = parsed.as_str();
    let stored: Option<(String, String)> = conn
        .query_row(
            "SELECT prompts_json, skills_json FROM context_bindings WHERE scope = ?1",
            params![canonical],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match stored {
        Some((prompts, skills)) => Ok(Binding {
            scope: canonical,
            prompts: serde_json::from_str(&prompts)?,
            skills: serde_json::from_str(&skills)?,
        }),
        None => Ok(Binding {
            scope: canonical,
            prompts: Vec::new(),
            skills: Vec::new(),
        }),
    }
}

/// Delete the binding belonging to a Workspace that is being removed.
pub(crate) fn remove_workspace_binding(
    tx: &rusqlite::Transaction<'_>,
    id: &myrlet_protocol::WorkspaceId,
) -> Result<(), StoreError> {
    let scope = BindingScope::Workspace(id.clone()).as_str();
    tx.execute(
        "DELETE FROM context_bindings WHERE scope = ?1",
        params![scope],
    )?;
    Ok(())
}

fn validation(error: ContextValidationError) -> StoreError {
    StoreError::invalid(error.to_string())
}
