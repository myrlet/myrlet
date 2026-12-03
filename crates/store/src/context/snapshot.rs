//! Resolve bindings into the immutable snapshot written by the first committed claim.

use std::collections::HashSet;

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    Binding, BindingScope, ClaimContextSnapshot, ContextPrompt, ContextSkill, ContextSkillFile,
    TaskId, WorkerId, WorkspaceId, MAX_CONTEXT_SNAPSHOT_BYTES,
};

use crate::context::catalog::load_files;
use crate::error::StoreError;

/// Resolve Hub, Workspace, and claiming Worker bindings, then enforce the fixed 1 MiB budget.
pub fn resolve_context_snapshot(
    conn: &Connection,
    workspace_id: &WorkspaceId,
    worker_id: &WorkerId,
) -> Result<ClaimContextSnapshot, StoreError> {
    let scopes = [
        BindingScope::Hub,
        BindingScope::Workspace(workspace_id.clone()),
        BindingScope::Worker(worker_id.clone()),
    ];
    let mut bindings = Vec::with_capacity(scopes.len());
    for scope in &scopes {
        bindings.push(load_binding(conn, &scope.as_str())?);
    }
    let worker_prompts: HashSet<&str> = bindings[2].prompts.iter().map(String::as_str).collect();
    let workspace_prompts: HashSet<&str> = bindings[1].prompts.iter().map(String::as_str).collect();

    let mut prompts = Vec::new();
    for (index, binding) in bindings.iter().enumerate() {
        for name in &binding.prompts {
            // A repeated name appears once at its most specific position.
            if (index == 0
                && (workspace_prompts.contains(name.as_str())
                    || worker_prompts.contains(name.as_str())))
                || (index == 1 && worker_prompts.contains(name.as_str()))
            {
                continue;
            }
            let text = prompt_text(conn, name)?;
            prompts.push(ContextPrompt {
                name: name.clone(),
                source: binding.scope.clone(),
                text,
            });
        }
    }

    let mut skills: Vec<ContextSkill> = Vec::new();
    let mut skill_position: std::collections::HashMap<String, usize> =
        std::collections::HashMap::new();
    for binding in &bindings {
        for name in &binding.skills {
            if let Some(position) = skill_position.get(name).copied() {
                let sources = &mut skills[position].sources;
                if !sources.contains(&binding.scope) {
                    sources.push(binding.scope.clone());
                }
                continue;
            }
            let description = skill_description(conn, name)?;
            let files = load_files(conn, name)?
                .into_iter()
                .map(|file| ContextSkillFile {
                    path: file.path,
                    text: file.text,
                })
                .collect();
            skill_position.insert(name.clone(), skills.len());
            skills.push(ContextSkill {
                name: name.clone(),
                sources: vec![binding.scope.clone()],
                description,
                files,
            });
        }
    }

    let snapshot = ClaimContextSnapshot {
        workspace_id: workspace_id.clone(),
        prompts,
        skills,
    };
    let size = serde_json::to_vec(&snapshot)?.len();
    if size > MAX_CONTEXT_SNAPSHOT_BYTES {
        return Err(StoreError::ContextSnapshotTooLarge {
            size,
            limit: MAX_CONTEXT_SNAPSHOT_BYTES,
        });
    }
    Ok(snapshot)
}

/// Read the snapshot already captured for a committed claim (replay path).
pub fn load_claimed_context(
    conn: &Connection,
    task_id: &TaskId,
) -> Result<ClaimContextSnapshot, StoreError> {
    let raw: Option<String> = conn
        .query_row(
            "SELECT claimed_context_json FROM tasks WHERE id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    let raw = raw.ok_or_else(|| StoreError::corrupt("committed claim has no context snapshot"))?;
    serde_json::from_str(&raw).map_err(StoreError::from)
}

fn load_binding(conn: &Connection, scope: &str) -> Result<Binding, StoreError> {
    let stored: Option<(String, String)> = conn
        .query_row(
            "SELECT prompts_json, skills_json FROM context_bindings WHERE scope = ?1",
            params![scope],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    match stored {
        Some((prompts, skills)) => Ok(Binding {
            scope: scope.to_string(),
            prompts: serde_json::from_str(&prompts)?,
            skills: serde_json::from_str(&skills)?,
        }),
        None => Ok(Binding {
            scope: scope.to_string(),
            prompts: Vec::new(),
            skills: Vec::new(),
        }),
    }
}

fn prompt_text(conn: &Connection, name: &str) -> Result<String, StoreError> {
    conn.query_row(
        "SELECT text FROM prompts WHERE name = ?1",
        params![name],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| StoreError::corrupt(format!("bound prompt {name:?} is missing")))
}

fn skill_description(conn: &Connection, name: &str) -> Result<String, StoreError> {
    conn.query_row(
        "SELECT description FROM skills WHERE name = ?1",
        params![name],
        |row| row.get(0),
    )
    .optional()?
    .ok_or_else(|| StoreError::corrupt(format!("bound skill {name:?} is missing")))
}
