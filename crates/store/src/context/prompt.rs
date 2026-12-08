//! One optional Prompt per `hub`, `space:<id>`, or `worker:<id>` scope.

use rusqlite::{params, Connection, OptionalExtension};

use myrlet_protocol::{
    is_default_prompt, validate_prompt_text, DeletePromptResponse, Prompt, PromptListResponse,
    PromptScope, PromptSummary, PutPromptRequest, DEFAULT_HUB_PROMPT,
};

use crate::error::StoreError;

pub fn list_prompts(conn: &Connection) -> Result<PromptListResponse, StoreError> {
    let mut stmt = conn.prepare(
        "SELECT id, length(CAST(text AS BLOB)), created_at_ms, updated_at_ms, \
                id = 'hub' AND text = ?1 \
         FROM prompts ORDER BY id",
    )?;
    let rows = stmt.query_map([DEFAULT_HUB_PROMPT], |row| {
        let id: String = row.get(0)?;
        let name = PromptScope::parse(&id)
            .map(|scope| scope.name())
            .ok_or_else(|| {
                rusqlite::Error::InvalidParameterName(format!(
                    "stored prompt {id:?} is not a scope"
                ))
            })?;
        Ok(PromptSummary {
            id,
            name,
            byte_length: row.get::<_, i64>(1)?.try_into().unwrap_or(0),
            is_default: row.get::<_, i64>(4)? != 0,
            created_at_ms: row.get(2)?,
            updated_at_ms: row.get(3)?,
        })
    })?;
    let mut prompts = Vec::new();
    for row in rows {
        prompts.push(row?);
    }
    Ok(PromptListResponse { prompts })
}

pub fn get_prompt(conn: &Connection, id: &str) -> Result<Prompt, StoreError> {
    parse_scope(id)?;
    conn.query_row(
        "SELECT id, text, created_at_ms, updated_at_ms FROM prompts WHERE id = ?1",
        params![id],
        prompt_row,
    )
    .optional()?
    .ok_or(StoreError::NotFound)
}

pub fn put_prompt(
    conn: &mut Connection,
    id: &str,
    request: &PutPromptRequest,
    now_ms: i64,
) -> Result<Prompt, StoreError> {
    let scope = parse_scope(id)?;
    validate_prompt_text(&request.text).map_err(|error| StoreError::invalid(error.to_string()))?;
    let tx = conn.transaction()?;
    require_scope_target(&tx, &scope)?;
    let created_at_ms = tx
        .query_row(
            "SELECT created_at_ms FROM prompts WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
        .optional()?
        .unwrap_or(now_ms);
    tx.execute(
        "INSERT INTO prompts (id, text, created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(id) DO UPDATE SET text = excluded.text, updated_at_ms = excluded.updated_at_ms",
        params![id, request.text, created_at_ms, now_ms],
    )?;
    tx.commit()?;
    Ok(Prompt {
        id: id.to_string(),
        name: scope.name(),
        text: request.text.clone(),
        is_default: is_default_prompt(id, &request.text),
        created_at_ms,
        updated_at_ms: now_ms,
    })
}

pub fn delete_prompt(conn: &mut Connection, id: &str) -> Result<DeletePromptResponse, StoreError> {
    parse_scope(id)?;
    let removed = conn.execute("DELETE FROM prompts WHERE id = ?1", params![id])?;
    if removed == 0 {
        return Err(StoreError::NotFound);
    }
    Ok(DeletePromptResponse {
        id: id.to_string(),
        removed: true,
    })
}

/// Delete the Space Prompt belonging to a Space that is being removed.
pub(crate) fn remove_space_prompt(
    tx: &rusqlite::Transaction<'_>,
    id: &myrlet_protocol::SpaceId,
) -> Result<(), StoreError> {
    let prompt_id = PromptScope::Space(id.clone()).id();
    tx.execute("DELETE FROM prompts WHERE id = ?1", params![prompt_id])?;
    Ok(())
}

fn parse_scope(id: &str) -> Result<PromptScope, StoreError> {
    PromptScope::parse(id).ok_or_else(|| {
        StoreError::invalid("a Prompt ID must be hub, space:<space-id>, or worker:<worker-id>")
    })
}

/// A `space:`/`worker:` Prompt requires the referenced Space or Worker to exist.
fn require_scope_target(conn: &Connection, scope: &PromptScope) -> Result<(), StoreError> {
    let (table, column, id) = match scope {
        PromptScope::Hub => return Ok(()),
        PromptScope::Space(id) => ("spaces", "id", id.as_str()),
        PromptScope::Worker(id) => ("workers", "worker_id", id.as_str()),
    };
    let sql = format!("SELECT 1 FROM {table} WHERE {column} = ?1");
    let exists: Option<i64> = conn
        .query_row(&sql, params![id], |row| row.get(0))
        .optional()?;
    if exists.is_none() {
        return Err(StoreError::NotFound);
    }
    Ok(())
}

fn prompt_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<Prompt> {
    let id: String = row.get(0)?;
    let text: String = row.get(1)?;
    let name = PromptScope::parse(&id)
        .map(|scope| scope.name())
        .ok_or_else(|| {
            rusqlite::Error::InvalidParameterName(format!("stored prompt {id:?} is not a scope"))
        })?;
    Ok(Prompt {
        is_default: is_default_prompt(&id, &text),
        id,
        name,
        text,
        created_at_ms: row.get(2)?,
        updated_at_ms: row.get(3)?,
    })
}
