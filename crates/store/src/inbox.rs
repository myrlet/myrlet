//! Shared operator Inbox. Verify the actual sender and current Task scope on every
//! operation, including replay. Message content never goes into the invalidation ring.

use protocol::{
    CreateMessageRequest, HubEventEnvelope, InboxCursor, InboxMessage, InboxPage, PermissionTier,
    TaskId, UpdateMessageRequest, WorkerId, MAX_INBOX_LIMIT, MAX_INBOX_MARKDOWN_BYTES,
};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};

use crate::access::Coordinator;
use crate::events::invalidation;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::inbox_api::InboxMutation;
use crate::StoreError;

pub const EVENT_INBOX_CHANGED: &str = "inbox.changed";

const SELECT: &str = "SELECT id, sender_worker_id, task_id, markdown, created_at_ms, \
                      updated_at_ms, read_at_ms FROM inbox_messages m";

fn map_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<InboxMessage> {
    Ok(InboxMessage {
        id: row.get(0)?,
        sender_worker_id: WorkerId::new(row.get::<_, String>(1)?),
        task_id: row.get::<_, Option<String>>(2)?.map(TaskId::new),
        markdown: row.get(3)?,
        created_at_ms: row.get(4)?,
        updated_at_ms: row.get(5)?,
        read_at_ms: row.get(6)?,
    })
}

/// Apply identical visibility to individual reads, edits and pages before LIMIT.
fn visible_messages(
    conn: &Connection,
    caller: &Coordinator,
) -> Result<(String, Vec<Value>), StoreError> {
    let mut sql = format!("{SELECT} WHERE 1=1");
    let mut values = Vec::new();
    if let Some((sender, tier)) = caller.verified_worker(conn)? {
        sql.push_str(" AND m.sender_worker_id = ?");
        values.push(Value::Text(sender.as_str().to_owned()));
        if tier == PermissionTier::Worker {
            sql.push_str(
                " AND EXISTS (SELECT 1 FROM task_claims c WHERE c.task_id = m.task_id \
                          AND c.worker_id = m.sender_worker_id)",
            );
        }
    }
    Ok((sql, values))
}

pub(crate) fn get_message(
    conn: &Connection,
    caller: &Coordinator,
    id: &str,
) -> Result<InboxMessage, StoreError> {
    let (mut sql, mut values) = visible_messages(conn, caller)?;
    sql.push_str(" AND m.id = ?");
    values.push(Value::Text(id.to_owned()));
    conn.query_row(&sql, params_from_iter(values), map_message)
        .optional()?
        .ok_or(StoreError::NotFound)
}

pub(crate) fn list_messages(
    conn: &Connection,
    caller: &Coordinator,
    limit: usize,
    cursor: Option<InboxCursor>,
) -> Result<InboxPage, StoreError> {
    if !(1..=MAX_INBOX_LIMIT).contains(&limit) {
        return Err(StoreError::invalid("invalid Inbox page size"));
    }
    let (mut sql, mut values) = visible_messages(conn, caller)?;
    if let Some(cursor) = cursor {
        sql.push_str(" AND (m.created_at_ms, m.id) < (?, ?)");
        values.push(Value::Integer(cursor.created_at_ms));
        values.push(Value::Text(cursor.id));
    }
    sql.push_str(" ORDER BY m.created_at_ms DESC, m.id DESC LIMIT ?");
    values.push(Value::Integer((limit + 1) as i64));
    let mut stmt = conn.prepare(&sql)?;
    let mut messages = Vec::new();
    let mut used = 2;
    let mut encoded = Vec::new();
    let mut truncated = false;
    for row in stmt.query_map(params_from_iter(values), map_message)? {
        let item = row?;
        encoded.clear();
        serde_json::to_writer(&mut encoded, &item)?;
        used += encoded.len() + usize::from(!messages.is_empty());
        if messages.len() == limit || used > crate::reads::PAGE_BYTES {
            truncated = true;
            break;
        }
        messages.push(item);
    }
    let next_cursor = if truncated {
        messages.last().map(|message| {
            InboxCursor {
                created_at_ms: message.created_at_ms,
                id: message.id.clone(),
            }
            .encode()
        })
    } else {
        None
    };
    Ok(InboxPage {
        messages,
        next_cursor,
    })
}

fn changed_event(now_ms: i64) -> HubEventEnvelope {
    invalidation(EVENT_INBOX_CHANGED, serde_json::json!({}), now_ms)
}

pub(crate) fn create_message(
    conn: &mut Connection,
    key: &str,
    caller: &Coordinator,
    request: &CreateMessageRequest,
    now_ms: i64,
) -> Result<InboxMutation, StoreError> {
    request
        .validate()
        .map_err(|e| StoreError::invalid(e.to_string()))?;
    let digest = digest_request(request)?;
    let tx = conn.transaction()?;
    let (sender, tier) = caller.verified_worker(&tx)?.ok_or(StoreError::Forbidden)?;
    match (&request.task_id, tier) {
        (None, PermissionTier::Worker) => {
            return Err(StoreError::invalid(
                "a worker-tier sender must reference a Task it claimed",
            ))
        }
        (Some(id), PermissionTier::Worker) if !crate::scoped::worker_claimed(&tx, sender, id)? => {
            return Err(StoreError::NotFound);
        }
        (Some(id), PermissionTier::Owner) => {
            let exists: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE id=?1)",
                [id.as_str()],
                |row| row.get(0),
            )?;
            if !exists {
                return Err(StoreError::NotFound);
            }
        }
        _ => {}
    }
    let scope = IdempotencyScope::new("inbox.create", Some(sender), key);
    if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
        return Ok((serde_json::from_str(&hit.response_json)?, None, true));
    }
    let message = InboxMessage {
        id: protocol::generate_message_id(),
        sender_worker_id: sender.clone(),
        task_id: request.task_id.clone(),
        markdown: request.markdown.clone(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
        read_at_ms: None,
    };
    tx.execute(
        "INSERT INTO inbox_messages (id, sender_worker_id, task_id, markdown, \
         created_at_ms, updated_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?5)",
        params![
            message.id,
            sender.as_str(),
            message.task_id.as_ref().map(TaskId::as_str),
            message.markdown,
            now_ms
        ],
    )?;
    record_idempotency(
        &tx,
        scope,
        &digest,
        &serde_json::to_string(&message)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((message, Some(changed_event(now_ms)), false))
}

pub(crate) fn update_message(
    conn: &mut Connection,
    key: &str,
    caller: &Coordinator,
    id: &str,
    request: &UpdateMessageRequest,
    now_ms: i64,
) -> Result<InboxMutation, StoreError> {
    request
        .validate()
        .map_err(|e| StoreError::invalid(e.to_string()))?;
    let digest = digest_request(&(id, request))?;
    let tx = conn.transaction()?;
    let mut message = get_message(&tx, caller, id)?;
    if matches!(caller, Coordinator::Admin) != matches!(request, UpdateMessageRequest::Read(_)) {
        return Err(StoreError::Forbidden);
    }
    let scope = IdempotencyScope::new("inbox.update", caller.owner(), key);
    if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
        return Ok((serde_json::from_str(&hit.response_json)?, None, true));
    }
    let changed = match request {
        UpdateMessageRequest::Read(read) => {
            let changed = *read != message.read_at_ms.is_some();
            if changed {
                message.read_at_ms = read.then_some(now_ms);
                tx.execute(
                    "UPDATE inbox_messages SET read_at_ms=?1 WHERE id=?2",
                    params![message.read_at_ms, id],
                )?;
            }
            changed
        }
        UpdateMessageRequest::Markdown(text) | UpdateMessageRequest::Append(text) => {
            if matches!(request, UpdateMessageRequest::Append(_)) {
                message.markdown.push_str(text);
            } else {
                message.markdown.clone_from(text);
            }
            if message.markdown.len() > MAX_INBOX_MARKDOWN_BYTES {
                return Err(StoreError::invalid("combined message exceeds 64 KiB"));
            }
            message.read_at_ms = None;
            message.updated_at_ms = now_ms;
            tx.execute(
                "UPDATE inbox_messages SET markdown=?1, updated_at_ms=?2, read_at_ms=NULL WHERE id=?3",
                params![message.markdown, now_ms, id],
            )?;
            true
        }
    };
    record_idempotency(
        &tx,
        scope,
        &digest,
        &serde_json::to_string(&message)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((message, changed.then(|| changed_event(now_ms)), false))
}
