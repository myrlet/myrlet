//! The shared operator Inbox: content, sender identity, and the single read marker.
//!
//! A message is written by one authenticated Worker and gives no authority over the Task it
//! references. The sender alone may change its content; only Admin manages `read_at_ms`.
//! Every operation re-checks the Worker's current credential, tier, and Task visibility,
//! including an idempotent replay. Inaccessible records are hidden as `NotFound`.

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension};
use subtle::ConstantTimeEq;

use protocol::{
    sha256_hex, CreateMessageRequest, HubEventEnvelope, InboxCursor, InboxMessage, InboxPage,
    TaskId, UpdateMessageRequest, WorkerId, MAX_INBOX_MARKDOWN_BYTES,
};

use crate::error::StoreError;
use crate::events::invalidation;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::workers::{load_worker, WorkerRow};

/// The one Inbox invalidation kind. Its payload is empty: clients re-fetch visible pages.
pub const EVENT_INBOX_CHANGED: &str = "inbox.changed";

const OP_CREATE: &str = "inbox.create";
const OP_UPDATE: &str = "inbox.update";

const COLUMNS: &str =
    "m.id, m.sender_worker_id, m.task_id, m.markdown, m.created_at_ms, m.updated_at_ms, \
     m.read_at_ms";

/// The authenticated principal of one Inbox operation.
///
/// The Worker form retains the presented bearer's digest so the store re-verifies the
/// credential inside its own transaction instead of trusting the HTTP boundary.
#[derive(Clone)]
pub enum InboxCaller {
    Admin,
    Worker { worker_id: WorkerId, digest: String },
}

impl InboxCaller {
    /// Bind the caller's Worker identity to the bearer it authenticated with.
    pub fn worker(worker_id: WorkerId, bearer: &str) -> Self {
        Self::Worker {
            worker_id,
            digest: sha256_hex(bearer.as_bytes()),
        }
    }

    fn worker_scope(&self) -> Option<&WorkerId> {
        match self {
            Self::Admin => None,
            Self::Worker { worker_id, .. } => Some(worker_id),
        }
    }

    /// Recheck the stored verifier and revocation, returning the current Worker row.
    fn authenticate(&self, conn: &Connection) -> Result<Option<WorkerRow>, StoreError> {
        let Self::Worker { worker_id, digest } = self else {
            return Ok(None);
        };
        let worker = match load_worker(conn, worker_id) {
            Ok(worker) => worker,
            Err(StoreError::NotFound) => return Err(StoreError::Unauthorized),
            Err(error) => return Err(error),
        };
        if worker.revoked {
            return Err(StoreError::Unauthorized);
        }
        let stored: String = conn.query_row(
            "SELECT token_sha256 FROM workers WHERE worker_id = ?1",
            params![worker_id.as_str()],
            |row| row.get(0),
        )?;
        if !bool::from(stored.as_bytes().ct_eq(digest.as_bytes())) {
            return Err(StoreError::Unauthorized);
        }
        Ok(Some(worker))
    }
}

type MessageRow = (
    String,
    String,
    Option<String>,
    String,
    i64,
    i64,
    Option<i64>,
);

fn to_message(row: MessageRow) -> InboxMessage {
    InboxMessage {
        id: row.0,
        sender_worker_id: WorkerId::new(row.1),
        task_id: row.2.map(TaskId::new),
        markdown: row.3,
        created_at_ms: row.4,
        updated_at_ms: row.5,
        read_at_ms: row.6,
    }
}

fn map_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<InboxMessage> {
    Ok(to_message((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
    )))
}

/// Whether the Worker is an Owner-tier principal with global Task reads.
fn is_global(worker: &WorkerRow) -> bool {
    worker.permission_tier.is_global()
}

fn task_exists(conn: &Connection, task_id: &TaskId) -> Result<bool, StoreError> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE id = ?1)",
        params![task_id.as_str()],
        |row| row.get::<_, i64>(0),
    )? != 0)
}

/// Whether an Owner-tier sender may reference this Task: it must exist.
fn owner_task_reference(conn: &Connection, task_id: &TaskId) -> Result<bool, StoreError> {
    task_exists(conn, task_id)
}

/// Whether a Worker-tier sender may reference this Task: it must have claimed it.
fn worker_task_reference(
    conn: &Connection,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<bool, StoreError> {
    crate::scoped::worker_claimed(conn, worker_id, task_id)
}

/// Whether `worker` may see this message: its own, and still Task-eligible.
fn may_see(
    conn: &Connection,
    worker: &WorkerRow,
    message: &InboxMessage,
) -> Result<bool, StoreError> {
    if message.sender_worker_id != worker.worker_id {
        return Ok(false);
    }
    if is_global(worker) {
        return Ok(true);
    }
    match &message.task_id {
        Some(task_id) => worker_task_reference(conn, &worker.worker_id, task_id),
        None => Ok(false),
    }
}

/// Reject content that is blank or larger than the fixed bound.
fn validate_content(markdown: &str) -> Result<(), StoreError> {
    if markdown.trim().is_empty() {
        return Err(StoreError::invalid("inbox content must not be blank"));
    }
    if markdown.len() > MAX_INBOX_MARKDOWN_BYTES {
        return Err(StoreError::invalid(
            "inbox content exceeds the 64 KiB UTF-8 limit",
        ));
    }
    Ok(())
}

fn load_message(conn: &Connection, id: &str) -> Result<Option<InboxMessage>, StoreError> {
    let sql = format!("SELECT {COLUMNS} FROM inbox_messages m WHERE m.id = ?1");
    Ok(conn.query_row(&sql, params![id], map_message).optional()?)
}

fn changed_event(now_ms: i64) -> HubEventEnvelope {
    invalidation(EVENT_INBOX_CHANGED, serde_json::json!({}), now_ms)
}

/// Read one message visible to the caller; anything else is `NotFound`.
pub fn get_message(
    conn: &Connection,
    caller: &InboxCaller,
    id: &str,
) -> Result<InboxMessage, StoreError> {
    let worker = caller.authenticate(conn)?;
    let message = load_message(conn, id)?.ok_or(StoreError::NotFound)?;
    if let Some(worker) = &worker {
        if !may_see(conn, worker, &message)? {
            return Err(StoreError::NotFound);
        }
    }
    Ok(message)
}

/// The bounded page of messages visible to the caller, newest first.
pub fn list_messages(
    conn: &Connection,
    caller: &InboxCaller,
    limit: usize,
    cursor: Option<InboxCursor>,
) -> Result<InboxPage, StoreError> {
    let worker = caller.authenticate(conn)?;
    let mut sql = format!("SELECT {COLUMNS} FROM inbox_messages m WHERE 1 = 1");
    let mut values: Vec<Value> = Vec::new();
    if let Some(worker) = &worker {
        values.push(Value::Text(worker.worker_id.as_str().to_owned()));
        sql.push_str(" AND m.sender_worker_id = ?");
        if !is_global(worker) {
            sql.push_str(
                " AND m.task_id IS NOT NULL AND EXISTS (SELECT 1 FROM tasks t \
                 WHERE t.id = m.task_id AND t.claimed_worker_id = m.sender_worker_id)",
            );
        }
    }
    if let Some(cursor) = &cursor {
        values.push(Value::Integer(cursor.created_at_ms));
        values.push(Value::Integer(cursor.created_at_ms));
        values.push(Value::Text(cursor.id.clone()));
        sql.push_str(" AND (m.created_at_ms < ? OR (m.created_at_ms = ? AND m.id < ?))");
    }
    sql.push_str(" ORDER BY m.created_at_ms DESC, m.id DESC LIMIT ?");
    values.push(Value::Integer(
        i64::try_from(limit.saturating_add(1)).unwrap_or(i64::MAX),
    ));

    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(values.iter()), map_message)?;
    let mut messages = Vec::new();
    for row in rows {
        messages.push(row?);
    }
    let next_cursor = if messages.len() > limit {
        messages.truncate(limit);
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

/// Create one message for the authenticated Worker sender.
pub fn create_message(
    conn: &mut Connection,
    idempotency_key: &str,
    caller: &InboxCaller,
    request: &CreateMessageRequest,
    now_ms: i64,
) -> Result<(InboxMessage, Option<HubEventEnvelope>, bool), StoreError> {
    request
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let digest = digest_request(request)?;
    let tx = conn.transaction()?;
    let worker = caller.authenticate(&tx)?.ok_or(StoreError::Forbidden)?;
    let scope = IdempotencyScope::new(OP_CREATE, caller.worker_scope(), idempotency_key);
    if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
        let message: InboxMessage = serde_json::from_str(&hit.response_json)?;
        // A replay still re-checks the sender's current visibility before revealing it.
        if !may_see(&tx, &worker, &message)? {
            return Err(StoreError::NotFound);
        }
        return Ok((message, None, true));
    }
    match &request.task_id {
        Some(task_id) => {
            let visible = if is_global(&worker) {
                owner_task_reference(&tx, task_id)?
            } else {
                worker_task_reference(&tx, &worker.worker_id, task_id)?
            };
            if !visible {
                return Err(if is_global(&worker) {
                    StoreError::invalid("taskId does not reference an existing Task")
                } else {
                    StoreError::NotFound
                });
            }
        }
        None if !is_global(&worker) => {
            return Err(StoreError::invalid(
                "a worker-tier sender must reference a Task it claimed",
            ));
        }
        None => {}
    }
    let message = InboxMessage {
        id: protocol::generate_message_id(),
        sender_worker_id: worker.worker_id.clone(),
        task_id: request.task_id.clone(),
        markdown: request.markdown.clone(),
        created_at_ms: now_ms,
        updated_at_ms: now_ms,
        read_at_ms: None,
    };
    tx.execute(
        "INSERT INTO inbox_messages (id, sender_worker_id, task_id, markdown, \
         created_at_ms, updated_at_ms, read_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?5, NULL)",
        params![
            message.id,
            message.sender_worker_id.as_str(),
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

/// Replace, append to, or mark one message, under the caller's current authority.
pub fn update_message(
    conn: &mut Connection,
    idempotency_key: &str,
    caller: &InboxCaller,
    id: &str,
    request: &UpdateMessageRequest,
    now_ms: i64,
) -> Result<(InboxMessage, Option<HubEventEnvelope>, bool), StoreError> {
    request
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let digest = digest_request(&serde_json::json!({
        "messageId": id,
        "request": request,
    }))?;
    let tx = conn.transaction()?;
    let worker = caller.authenticate(&tx)?;
    let scope = IdempotencyScope::new(OP_UPDATE, caller.worker_scope(), idempotency_key);
    if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
        let message: InboxMessage = serde_json::from_str(&hit.response_json)?;
        // A replay never re-applies the write, so an Admin marker stays where it was.
        if let Some(worker) = &worker {
            if !may_see(&tx, worker, &message)? {
                return Err(StoreError::NotFound);
            }
        }
        return Ok((message, None, true));
    }
    let current = load_message(&tx, id)?.ok_or(StoreError::NotFound)?;
    // Only a real state change publishes an invalidation; an already-satisfied marker read
    // is still an idempotent success.
    let mut changed = true;
    let updated = match (worker, request.read) {
        // Admin alone manages the one shared marker; it never changes content or content
        // stamps.
        (None, Some(read)) => {
            let read_at_ms = read.then_some(current.read_at_ms.unwrap_or(now_ms));
            if read_at_ms != current.read_at_ms {
                tx.execute(
                    "UPDATE inbox_messages SET read_at_ms = ?1 WHERE id = ?2",
                    params![read_at_ms, id],
                )?;
            } else {
                changed = false;
            }
            InboxMessage {
                read_at_ms,
                ..current
            }
        }
        (None, None) => return Err(StoreError::Forbidden),
        // The read marker is not a Worker operation.
        (Some(_), Some(_)) => return Err(StoreError::Forbidden),
        (Some(worker), None) => {
            if current.sender_worker_id != worker.worker_id || !may_see(&tx, &worker, &current)? {
                return Err(StoreError::NotFound);
            }
            let markdown = match (&request.markdown, &request.append) {
                (Some(markdown), _) => markdown.clone(),
                (None, Some(append)) => {
                    let mut combined = current.markdown.clone();
                    combined.push_str(append);
                    combined
                }
                (None, None) => unreachable!("the request validated exactly one member"),
            };
            validate_content(&markdown)?;
            tx.execute(
                "UPDATE inbox_messages SET markdown = ?1, updated_at_ms = ?2, read_at_ms = NULL \
                 WHERE id = ?3",
                params![markdown, now_ms, id],
            )?;
            InboxMessage {
                markdown,
                updated_at_ms: now_ms,
                read_at_ms: None,
                ..current
            }
        }
    };
    record_idempotency(
        &tx,
        scope,
        &digest,
        &serde_json::to_string(&updated)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok((updated, changed.then(|| changed_event(now_ms)), false))
}
