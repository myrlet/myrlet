//! The immutable claim snapshot captured by the first committed claim.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    ClaimContextSnapshot, PromptScope, SpaceId, TaskDefinition, TaskId, WorkerId, MAX_CONTEXT_BYTES,
};

use crate::error::StoreError;

/// Read the three scoped Prompts and check the fixed Context budget.
///
/// The caller measures `snapshot` plus the serialized `TaskDefinition` before writing any
/// claim field; a too-large Context is `ContextSnapshotTooLarge` and leaves the Task queued.
pub fn resolve_context_snapshot(
    conn: &Connection,
    space_id: &SpaceId,
    worker_id: &WorkerId,
    definition: &TaskDefinition,
) -> Result<ClaimContextSnapshot, StoreError> {
    let snapshot = ClaimContextSnapshot {
        space_id: space_id.clone(),
        worker_id: worker_id.clone(),
        hub_prompt: prompt_text(conn, &PromptScope::Hub.id())?,
        space_prompt: prompt_text(conn, &PromptScope::Space(space_id.clone()).id())?,
        worker_prompt: prompt_text(conn, &PromptScope::Worker(worker_id.clone()).id())?,
    };
    let size = serde_json::to_vec(&snapshot)?.len() + serde_json::to_vec(definition)?.len();
    if size > MAX_CONTEXT_BYTES {
        return Err(StoreError::ContextSnapshotTooLarge {
            size,
            limit: MAX_CONTEXT_BYTES,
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
            "SELECT claimed_context_json FROM task_claims WHERE task_id = ?1",
            params![task_id.as_str()],
            |row| row.get(0),
        )
        .optional()?
        .ok_or(StoreError::NotFound)?;
    let raw = raw.ok_or_else(|| StoreError::corrupt("committed claim has no context snapshot"))?;
    serde_json::from_str(&raw).map_err(StoreError::from)
}

fn prompt_text(conn: &Connection, id: &str) -> Result<Option<String>, StoreError> {
    Ok(conn
        .query_row(
            "SELECT text FROM prompts WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?)
}
