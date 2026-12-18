//! Shared operator Inbox. Verify the actual sender, tier, originating Task, and one-shot
//! answer lifecycle on every operation, including replay. Message content never goes into
//! the invalidation ring.

use protocol::{
    inbox_answer_request_id, AnswerMessageRequest, ControlOperation, CreateMessageRequest,
    HubEventEnvelope, InboxAnswer, InboxCursor, InboxDecision, InboxMessage, InboxPage,
    InboxResponder, InboxSummaryCursor, InboxSummaryPage, InboxTaskSummary, TaskControlReply,
    UpdateMessageRequest, MAX_INBOX_LIMIT, MAX_INBOX_SUMMARY_LIMIT,
};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};

use crate::access::Coordinator;
use crate::error::{stored_id, StoreError};
use crate::events::invalidation;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::inbox_api::InboxMutation;

pub const EVENT_INBOX_CHANGED: &str = "inbox.changed";

const SELECT: &str = "SELECT m.id, m.sender_worker_id, m.task_id, m.markdown, \
                      m.created_at_ms, m.read_at_ms, m.decision_json, m.withdrawn_at_ms, \
                      a.message_id, a.choice_id, a.text, a.responder_kind, \
                      a.responder_worker_id, a.answered_at_ms, a.append_json \
                      FROM inbox_messages m LEFT JOIN inbox_answers a ON a.message_id = m.id";

fn decode_json<T: serde::de::DeserializeOwned>(raw: &str, column: usize) -> rusqlite::Result<T> {
    serde_json::from_str(raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            column,
            rusqlite::types::Type::Text,
            Box::new(error),
        )
    })
}

fn map_message(row: &rusqlite::Row<'_>) -> rusqlite::Result<InboxMessage> {
    let decision: Option<String> = row.get(6)?;
    let decision = decision
        .as_deref()
        .map(|raw| decode_json::<InboxDecision>(raw, 6))
        .transpose()?;
    let answered: Option<String> = row.get(8)?;
    let answer = if answered.is_some() {
        let choice_id: Option<String> = row.get(9)?;
        let text: Option<String> = row.get(10)?;
        let kind: String = row.get(11)?;
        let worker_id: Option<String> = row.get(12)?;
        let answered_by = match (kind.as_str(), worker_id) {
            ("admin", None) => InboxResponder::Admin,
            ("worker", Some(worker_id)) => InboxResponder::Worker {
                worker_id: stored_id("inbox_answers.responder_worker_id", worker_id)?,
            },
            _ => {
                return Err(rusqlite::Error::InvalidColumnType(
                    11,
                    "responder".into(),
                    rusqlite::types::Type::Text,
                ))
            }
        };
        let append_json: String = row.get(14)?;
        Some(InboxAnswer {
            choice_id,
            text,
            answered_by,
            answered_at_ms: row.get(13)?,
            append_result: decode_json::<TaskControlReply>(&append_json, 14)?,
        })
    } else {
        None
    };
    Ok(InboxMessage {
        id: row.get(0)?,
        sender_worker_id: stored_id("inbox_messages.sender_worker_id", row.get::<_, String>(1)?)?,
        task_id: stored_id("inbox_messages.task_id", row.get::<_, String>(2)?)?,
        markdown: row.get(3)?,
        created_at_ms: row.get(4)?,
        read_at_ms: row.get(5)?,
        decision,
        answer,
        withdrawn_at_ms: row.get(7)?,
    })
}

fn load_message(conn: &Connection, id: &str) -> Result<InboxMessage, StoreError> {
    let sql = format!("{SELECT} WHERE m.id = ?1");
    conn.query_row(&sql, [id], map_message)
        .optional()?
        .ok_or(StoreError::NotFound)
}

/// Require Admin or an Owner-tier Worker, rechecking the current credential and tier, and
/// return the durable responder attribution for this authorized operation.
fn shared_responder(conn: &Connection, caller: &Coordinator) -> Result<InboxResponder, StoreError> {
    match caller.verified_worker(conn)? {
        Some((worker_id, tier)) if tier.is_global() => Ok(InboxResponder::Worker {
            worker_id: worker_id.clone(),
        }),
        Some(_) => Err(StoreError::OwnerTierRequired),
        None => Ok(InboxResponder::Admin),
    }
}

/// Require Admin or an Owner-tier Worker, rechecking the current credential and tier.
fn require_shared_reader(conn: &Connection, caller: &Coordinator) -> Result<(), StoreError> {
    shared_responder(conn, caller).map(|_| ())
}

pub(crate) fn get_message(
    conn: &Connection,
    caller: &Coordinator,
    id: &str,
) -> Result<InboxMessage, StoreError> {
    require_shared_reader(conn, caller)?;
    load_message(conn, id)
}

pub(crate) fn list_messages(
    conn: &Connection,
    caller: &Coordinator,
    limit: usize,
    cursor: Option<InboxCursor>,
) -> Result<InboxPage, StoreError> {
    require_shared_reader(conn, caller)?;
    if !(1..=MAX_INBOX_LIMIT).contains(&limit) {
        return Err(StoreError::invalid("invalid Inbox page size"));
    }
    let mut sql = format!("{SELECT} WHERE 1=1");
    let mut values = Vec::new();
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

/// Bounded per-Task aggregation over all Inbox messages, never one page only.
pub(crate) fn summary(
    conn: &Connection,
    caller: &Coordinator,
    limit: usize,
    cursor: Option<InboxSummaryCursor>,
) -> Result<InboxSummaryPage, StoreError> {
    require_shared_reader(conn, caller)?;
    if !(1..=MAX_INBOX_SUMMARY_LIMIT).contains(&limit) {
        return Err(StoreError::invalid("invalid Inbox summary page size"));
    }
    let mut stmt = conn.prepare(
        "WITH per_message AS ( \
           SELECT m.task_id AS task_id, \
                  CASE WHEN m.decision_json IS NOT NULL \
                            AND a.message_id IS NULL \
                            AND m.withdrawn_at_ms IS NULL THEN 1 ELSE 0 END AS pending_decision, \
                  CASE WHEN m.decision_json IS NULL AND m.read_at_ms IS NULL \
                       THEN 1 ELSE 0 END AS unread_notice \
           FROM inbox_messages m \
           LEFT JOIN inbox_answers a ON a.message_id = m.id \
           WHERE (?1 IS NULL OR m.task_id > ?1) \
         ), grouped AS ( \
           SELECT task_id, \
                  SUM(pending_decision) AS pending_decision_count, \
                  SUM(unread_notice) AS unread_notice_count \
           FROM per_message GROUP BY task_id \
         ) \
         SELECT task_id, pending_decision_count, unread_notice_count \
         FROM grouped \
         WHERE pending_decision_count > 0 OR unread_notice_count > 0 \
         ORDER BY task_id ASC LIMIT ?2",
    )?;
    let after = cursor.map(|cursor| cursor.task_id.to_string());
    let mut tasks = Vec::new();
    let mut rows = stmt.query(params![after, (limit + 1) as i64])?;
    while let Some(row) = rows.next()? {
        let task_id: String = row.get(0)?;
        let pending: i64 = row.get(1)?;
        let unread: i64 = row.get(2)?;
        tasks.push(InboxTaskSummary {
            task_id: stored_id("inbox_messages.task_id", task_id)?,
            pending_decision_count: pending.max(0) as u64,
            unread_notice_count: unread.max(0) as u64,
        });
    }
    let truncated = tasks.len() > limit;
    if truncated {
        tasks.truncate(limit);
    }
    let next_cursor = if truncated {
        tasks.last().map(|entry| {
            InboxSummaryCursor {
                task_id: entry.task_id.clone(),
            }
            .encode()
        })
    } else {
        None
    };
    Ok(InboxSummaryPage { tasks, next_cursor })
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
    let (sender, _tier) = caller.verified_worker(&tx)?.ok_or(StoreError::Forbidden)?;
    if !crate::scoped::worker_claimed(&tx, sender, &request.task_id)? {
        return Err(StoreError::NotFound);
    }
    let scope = IdempotencyScope::new("inbox.create", Some(sender), key);
    if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
        return Ok((serde_json::from_str(&hit.response_json)?, None, true));
    }
    let decision_json = request
        .decision
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let message = InboxMessage {
        id: protocol::generate_message_id(),
        sender_worker_id: sender.clone(),
        task_id: request.task_id.clone(),
        markdown: request.markdown.clone(),
        created_at_ms: now_ms,
        read_at_ms: None,
        decision: request.decision.clone(),
        answer: None,
        withdrawn_at_ms: None,
    };
    tx.execute(
        "INSERT INTO inbox_messages (id, sender_worker_id, task_id, markdown, decision_json, \
         created_at_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![
            message.id,
            sender.as_str(),
            message.task_id.as_str(),
            message.markdown,
            decision_json,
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
    // The shared read marker is Admin-only. Authorize before loading the row so a non-Admin
    // cannot distinguish an existing message ID from a missing one by its status code.
    if matches!(request, UpdateMessageRequest::Read(_)) && !matches!(caller, Coordinator::Admin) {
        return Err(StoreError::Forbidden);
    }
    let tx = conn.transaction()?;
    let mut message = load_message(&tx, id)?;
    match request {
        UpdateMessageRequest::Read(_) => {
            let scope = IdempotencyScope::new("inbox.update", caller.owner(), key);
            if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
                return Ok((serde_json::from_str(&hit.response_json)?, None, true));
            }
            let changed = matches!(request, UpdateMessageRequest::Read(read) if *read != message.read_at_ms.is_some());
            if changed {
                if let UpdateMessageRequest::Read(read) = request {
                    message.read_at_ms = read.then_some(now_ms);
                    tx.execute(
                        "UPDATE inbox_messages SET read_at_ms=?1 WHERE id=?2",
                        params![message.read_at_ms, id],
                    )?;
                }
            }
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
        UpdateMessageRequest::Withdraw(_) => {
            let Some((worker_id, tier)) = caller.verified_worker(&tx)? else {
                return Err(StoreError::Forbidden);
            };
            if message.sender_worker_id != *worker_id {
                return Err(if tier.is_global() {
                    StoreError::Forbidden
                } else {
                    StoreError::NotFound
                });
            }
            let scope = IdempotencyScope::new("inbox.update", caller.owner(), key);
            if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
                return Ok((serde_json::from_str(&hit.response_json)?, None, true));
            }
            if message.decision.is_none() {
                return Err(StoreError::invalid(
                    "only a decision request can be withdrawn",
                ));
            }
            if message.answer.is_some() {
                return Err(StoreError::InboxAlreadyAnswered);
            }
            let changed = message.withdrawn_at_ms.is_none();
            if changed {
                message.withdrawn_at_ms = Some(now_ms);
                tx.execute(
                    "UPDATE inbox_messages SET withdrawn_at_ms=?1 WHERE id=?2",
                    params![message.withdrawn_at_ms, id],
                )?;
            }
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
    }
}

/// Authorized answer target returned before the external Append is relayed.
pub struct AnswerReady {
    pub message: InboxMessage,
    /// Attribution and authorization decision fixed before the Append; record must preserve
    /// it even if the caller is later demoted, revoked, or rotated while the relay waits.
    pub responder: InboxResponder,
}

/// Result of checking an answer before relaying it to the originating Task.
pub enum AnswerPreparation {
    Replay(InboxMessage),
    Ready(AnswerReady),
}

fn validate_answer_for_message(
    message: &InboxMessage,
    request: &AnswerMessageRequest,
) -> Result<(), StoreError> {
    let decision = message
        .decision
        .as_ref()
        .ok_or_else(|| StoreError::invalid("Inbox message is not a decision request"))?;
    if message.withdrawn_at_ms.is_some() {
        return Err(StoreError::InboxWithdrawn);
    }
    if message.answer.is_some() {
        return Err(StoreError::InboxAlreadyAnswered);
    }
    request
        .validate_for(decision)
        .map_err(|error| StoreError::invalid(error.to_string()))
}

/// Recheck authorization/state and detect an idempotent replay before any Append is sent.
pub(crate) fn answer_preflight(
    conn: &mut Connection,
    key: &str,
    caller: &Coordinator,
    id: &str,
    request: &AnswerMessageRequest,
) -> Result<AnswerPreparation, StoreError> {
    let digest = digest_request(&(id, request))?;
    let tx = conn.transaction()?;
    let responder = shared_responder(&tx, caller)?;
    let message = load_message(&tx, id)?;
    let scope = IdempotencyScope::new("inbox.answer", caller.owner(), key);
    if let Some(hit) = check_idempotency(&tx, scope, &digest)? {
        return Ok(AnswerPreparation::Replay(serde_json::from_str(
            &hit.response_json,
        )?));
    }
    validate_answer_for_message(&message, request)?;
    Ok(AnswerPreparation::Ready(AnswerReady { message, responder }))
}

/// Persist the single answer and the originating-Task Append outcome atomically.
///
/// The authorization decision is fixed by [`answer_preflight`] before the external Append.
/// This deliberately does not re-authorize the caller: if the caller is demoted, revoked, or
/// rotated while the relay waits, an already-accepted Append still commits its answer instead
/// of being silently discarded. Replays still require current authorization at preflight.
pub(crate) fn answer_record(
    conn: &mut Connection,
    key: &str,
    responder: InboxResponder,
    id: &str,
    request: &AnswerMessageRequest,
    append_reply: TaskControlReply,
    now_ms: i64,
) -> Result<InboxMutation, StoreError> {
    let digest = digest_request(&(id, request))?;
    let tx = conn.transaction()?;
    let scope = IdempotencyScope::new(
        "inbox.answer",
        match &responder {
            InboxResponder::Admin => None,
            InboxResponder::Worker { worker_id } => Some(worker_id),
        },
        key,
    );
    if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
        return Ok((serde_json::from_str(&hit.response_json)?, None, true));
    }
    let mut message = load_message(&tx, id)?;
    validate_answer_for_message(&message, request)?;
    if append_reply.task_id != message.task_id
        || append_reply.operation != ControlOperation::Append
        || append_reply.request_id != inbox_answer_request_id(id)
    {
        return Err(StoreError::internal(
            "answer append result does not match its Inbox request",
        ));
    }
    let answered_by = responder;
    let choice_id = request.choice_id.clone();
    let text = request.text.clone();
    let append_json = serde_json::to_string(&append_reply)?;
    let (responder_kind, responder_worker_id) = match &answered_by {
        InboxResponder::Admin => ("admin", None),
        InboxResponder::Worker { worker_id } => ("worker", Some(worker_id.as_str())),
    };
    tx.execute(
        "INSERT INTO inbox_answers (message_id, choice_id, text, responder_kind, \
         responder_worker_id, answered_at_ms, append_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            id,
            choice_id.as_deref(),
            text.as_deref(),
            responder_kind,
            responder_worker_id,
            now_ms,
            append_json
        ],
    )?;
    message.answer = Some(InboxAnswer {
        choice_id,
        text,
        answered_by,
        answered_at_ms: now_ms,
        append_result: append_reply,
    });
    let response_json = serde_json::to_string(&message)?;
    record_idempotency(&tx, scope, &digest, &response_json, now_ms)?;
    tx.commit()?;
    Ok((message, Some(changed_event(now_ms)), false))
}
