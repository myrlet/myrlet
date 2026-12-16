//! Deliverable Link metadata: registration and removal, never fetched.

use rusqlite::{params, Connection, OptionalExtension};

use protocol::{
    is_deliverable_id, HubEventEnvelope, LinkRegistrationReceipt, LinkRegistrationRequest, TaskId,
    WorkerId, MAX_LINKS_PER_TASK,
};

use super::{validate_source_round, EVENT_DELIVERABLE};
use crate::error::StoreError;
use crate::events::invalidation;
use crate::task_row::load_task;

/// Register one Link; repeating the same ID and metadata is idempotent.
pub fn register_link(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    link_id: &str,
    request: &LinkRegistrationRequest,
    now_ms: i64,
) -> Result<(LinkRegistrationReceipt, Option<HubEventEnvelope>), StoreError> {
    request
        .validate()
        .map_err(|source| StoreError::invalid(source.to_string()))?;
    if !is_deliverable_id(link_id) {
        return Err(StoreError::invalid("Link ID is not valid"));
    }
    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|title| !title.is_empty())
        .map(str::to_owned);
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    validate_source_round(&tx, task_id, request.source_round_number)?;
    let existing: Option<(Option<String>, String, Option<i64>)> = tx
        .query_row(
            "SELECT title, url, source_round_number FROM task_links \
             WHERE task_id = ?1 AND link_id = ?2",
            params![task_id.as_str(), link_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .optional()?;
    if let Some((stored_title, stored_url, stored_round)) = existing {
        let stored_round = stored_round
            .map(|number| {
                u32::try_from(number)
                    .map_err(|_| StoreError::corrupt("stored Link source Round is invalid"))
            })
            .transpose()?;
        if stored_title != title
            || stored_url != request.url
            || stored_round != request.source_round_number
        {
            return Err(StoreError::LinkConflict);
        }
        tx.commit()?;
        return Ok((
            LinkRegistrationReceipt {
                task_id: task_id.clone(),
                link_id: link_id.to_string(),
            },
            None,
        ));
    }
    let count: i64 = tx.query_row(
        "SELECT COUNT(*) FROM task_links WHERE task_id = ?1",
        params![task_id.as_str()],
        |row| row.get(0),
    )?;
    if u64::try_from(count).unwrap_or(u64::MAX) >= MAX_LINKS_PER_TASK as u64 {
        return Err(StoreError::LinkLimitExceeded);
    }
    tx.execute(
        "INSERT INTO task_links (task_id, link_id, title, url, source_round_number) \
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![
            task_id.as_str(),
            link_id,
            title,
            request.url,
            request.source_round_number.map(i64::from)
        ],
    )?;
    let event = invalidation(
        EVENT_DELIVERABLE,
        serde_json::json!({ "taskId": task_id.as_str() }),
        now_ms,
    );
    tx.commit()?;
    Ok((
        LinkRegistrationReceipt {
            task_id: task_id.clone(),
            link_id: link_id.to_string(),
        },
        Some(event),
    ))
}

/// Remove one Link; affects nothing else in the Deliverable.
pub fn delete_link(
    conn: &mut Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
    link_id: &str,
    now_ms: i64,
) -> Result<Option<HubEventEnvelope>, StoreError> {
    let tx = conn.transaction()?;
    let task = load_task(&tx, task_id)?;
    crate::access::require_claimant(&tx, &task, worker_id)?;
    let deleted = tx.execute(
        "DELETE FROM task_links WHERE task_id = ?1 AND link_id = ?2",
        params![task_id.as_str(), link_id],
    )?;
    if deleted == 0 {
        return Err(StoreError::NotFound);
    }
    let event = invalidation(
        EVENT_DELIVERABLE,
        serde_json::json!({ "taskId": task_id.as_str() }),
        now_ms,
    );
    tx.commit()?;
    Ok(Some(event))
}
