//! Shared operator Inbox. Verify the actual sender, tier, originating Task, and one-shot
//! answer lifecycle on every operation, including replay. Message content never goes into
//! the invalidation ring.

use protocol::{
    inbox_answer_request_id, AnswerMessageRequest, ControlOperation, CreateMessageRequest,
    HubEventEnvelope, InboxAnswer, InboxCursor, InboxMessage, InboxPage, InboxResponder,
    InboxSummaryCursor, InboxSummaryPage, InboxTaskSummary, SpaceId, TaskControlReply,
    UpdateMessageRequest, MAX_INBOX_LIMIT, MAX_INBOX_SUMMARY_LIMIT,
};
use rusqlite::{params, params_from_iter, types::Value, Connection, OptionalExtension};

use crate::access::Coordinator;
use crate::error::{stored_id, StoreError};
use crate::events::invalidation;
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};
use crate::inbox_api::InboxMutation;

pub const EVENT_INBOX_CHANGED: &str = "inbox.changed";

fn load_message(conn: &Connection, id: &str) -> Result<InboxMessage, StoreError> {
    let sql = format!(
        "{} WHERE m.id = ?1 AND m.in_inbox = 1",
        crate::messages::MESSAGE_SELECT
    );
    conn.query_row(&sql, [id], crate::messages::message_row)
        .optional()?
        .ok_or(StoreError::NotFound)?
        .into_inbox()
}

/// Require Admin or an Owner-tier Worker, rechecking the current credential and tier, and
/// return the durable responder attribution for this authorized operation.
fn shared_responder(conn: &Connection, caller: &Coordinator) -> Result<InboxResponder, StoreError> {
    match caller.verified_worker(conn)? {
        Some((worker_id, tier, approval))
            if approval == protocol::WorkerApprovalStatus::Approved && tier.is_global() =>
        {
            Ok(InboxResponder::Worker {
                worker_id: worker_id.clone(),
            })
        }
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

pub(crate) const INBOX_MESSAGE_FILTER: &str = "m.in_inbox = 1";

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
    let (messages, next_cursor) = message_page(
        conn,
        INBOX_MESSAGE_FILTER,
        Vec::new(),
        limit,
        cursor.map(|cursor| (cursor.created_at_ms, cursor.id)),
        crate::messages::StoredMessage::into_inbox,
        |message| {
            InboxCursor {
                created_at_ms: message.created_at_ms,
                id: message.id.clone(),
            }
            .encode()
        },
    )?;
    Ok(InboxPage {
        messages,
        next_cursor,
    })
}

pub(crate) fn message_page_sql(filter: &str, with_cursor: bool) -> String {
    let mut sql = format!("{} WHERE {filter}", crate::messages::MESSAGE_SELECT);
    if with_cursor {
        sql.push_str(" AND (m.created_at_ms, m.id) < (?, ?)");
    }
    sql.push_str(" ORDER BY m.created_at_ms DESC, m.id DESC LIMIT ?");
    sql
}

pub(crate) fn message_page<Item: serde::Serialize>(
    conn: &Connection,
    filter: &'static str,
    mut values: Vec<Value>,
    limit: usize,
    before: Option<(i64, String)>,
    project: impl Fn(crate::messages::StoredMessage) -> Result<Item, StoreError>,
    encode_cursor: impl FnOnce(&Item) -> String,
) -> Result<(Vec<Item>, Option<String>), StoreError> {
    let with_cursor = before.is_some();
    if let Some((created_at_ms, id)) = before {
        values.push(Value::Integer(created_at_ms));
        values.push(Value::Text(id));
    }
    let sql = message_page_sql(filter, with_cursor);
    values.push(Value::Integer((limit + 1) as i64));
    let mut stmt = conn.prepare(&sql)?;
    let mut messages = Vec::new();
    let mut used = 2;
    let mut encoded = Vec::new();
    for row in stmt.query_map(params_from_iter(values), crate::messages::message_row)? {
        let item = project(row?)?;
        encoded.clear();
        serde_json::to_writer(&mut encoded, &item)?;
        used += encoded.len() + usize::from(!messages.is_empty());
        if messages.len() == limit || used > crate::reads::PAGE_BYTES {
            let next_cursor = messages.last().map(encode_cursor);
            return Ok((messages, next_cursor));
        }
        messages.push(item);
    }
    Ok((messages, None))
}

const INBOX_SUMMARY_SQL: &str = "SELECT m.task_id, \
                COUNT(*) FILTER (WHERE m.decision_json IS NOT NULL \
                                 AND a.message_id IS NULL \
                                 AND m.withdrawn_at_ms IS NULL) AS pending_decision_count, \
                COUNT(*) FILTER (WHERE m.decision_json IS NULL \
                                 AND m.read_at_ms IS NULL) AS unread_notice_count \
         FROM messages m \
         LEFT JOIN inbox_answers a ON a.message_id = m.id \
         WHERE m.in_inbox = 1 AND m.task_id > COALESCE(?1, '') \
         GROUP BY m.task_id \
         HAVING pending_decision_count > 0 OR unread_notice_count > 0 \
         ORDER BY m.task_id ASC LIMIT ?2";

fn inbox_summary_sql(space_filter: bool) -> &'static str {
    const SPACE_FILTERED: &str = "SELECT m.task_id, \
                COUNT(*) FILTER (WHERE m.decision_json IS NOT NULL \
                                 AND a.message_id IS NULL \
                                 AND m.withdrawn_at_ms IS NULL) AS pending_decision_count, \
                COUNT(*) FILTER (WHERE m.decision_json IS NULL \
                                 AND m.read_at_ms IS NULL) AS unread_notice_count \
         FROM messages m \
         LEFT JOIN inbox_answers a ON a.message_id = m.id \
         WHERE m.in_inbox = 1 AND m.task_id > COALESCE(?1, '') AND m.space_id = ?2 \
         GROUP BY m.task_id \
         HAVING pending_decision_count > 0 OR unread_notice_count > 0 \
         ORDER BY m.task_id ASC LIMIT ?3";
    if space_filter {
        SPACE_FILTERED
    } else {
        INBOX_SUMMARY_SQL
    }
}

/// `EXPLAIN QUERY PLAN` for the per-Task Inbox summary.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_inbox_summary(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(conn, &format!("EXPLAIN QUERY PLAN {INBOX_SUMMARY_SQL}"))
}

/// `EXPLAIN QUERY PLAN` for the Space-filtered per-Task Inbox summary.
#[cfg(any(test, feature = "test-support"))]
pub fn explain_inbox_summary_for_space(conn: &Connection) -> Result<Vec<String>, StoreError> {
    crate::query_plan::explain(
        conn,
        &format!("EXPLAIN QUERY PLAN {}", inbox_summary_sql(true)),
    )
}

/// Bounded per-Task aggregation over all Inbox messages, never one page only.
pub(crate) fn summary(
    conn: &Connection,
    caller: &Coordinator,
    limit: usize,
    cursor: Option<InboxSummaryCursor>,
) -> Result<InboxSummaryPage, StoreError> {
    summary_filtered(conn, caller, limit, cursor, None)
}

/// Space-filtered per-Task Inbox aggregation.
pub(crate) fn summary_for_space(
    conn: &Connection,
    caller: &Coordinator,
    limit: usize,
    cursor: Option<InboxSummaryCursor>,
    space_id: &SpaceId,
) -> Result<InboxSummaryPage, StoreError> {
    summary_filtered(conn, caller, limit, cursor, Some(space_id))
}

fn summary_filtered(
    conn: &Connection,
    caller: &Coordinator,
    limit: usize,
    cursor: Option<InboxSummaryCursor>,
    space_id: Option<&SpaceId>,
) -> Result<InboxSummaryPage, StoreError> {
    require_shared_reader(conn, caller)?;
    if !(1..=MAX_INBOX_SUMMARY_LIMIT).contains(&limit) {
        return Err(StoreError::invalid("invalid Inbox summary page size"));
    }
    let mut stmt = conn.prepare(inbox_summary_sql(space_id.is_some()))?;
    let after = cursor.map(|cursor| cursor.task_id.to_string());
    let mut tasks = Vec::new();
    let mut rows = match space_id {
        Some(space_id) => stmt.query(params![after, space_id.as_str(), (limit + 1) as i64])?,
        None => stmt.query(params![after, (limit + 1) as i64])?,
    };
    while let Some(row) = rows.next()? {
        let task_id: String = row.get(0)?;
        tasks.push(InboxTaskSummary {
            task_id: stored_id("messages.task_id", task_id)?,
            pending_decision_count: row.get::<_, i64>(1)? as u64,
            unread_notice_count: row.get::<_, i64>(2)? as u64,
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

pub(crate) fn changed_event(now_ms: i64) -> HubEventEnvelope {
    invalidation(EVENT_INBOX_CHANGED, serde_json::json!({}), now_ms)
}

/// One Inbox create commit: the message, invalidation, replay flag, and the post-commit
/// high-signal notification occurrence when this was a fresh attention-creating commit.
pub(crate) struct InboxCreateOutcome {
    pub message: InboxMessage,
    pub event: Option<HubEventEnvelope>,
    pub replay: bool,
    pub notification: Option<protocol::EventOccurrence>,
}

pub(crate) fn create_message(
    conn: &mut Connection,
    key: &str,
    caller: &Coordinator,
    request: &CreateMessageRequest,
    now_ms: i64,
) -> Result<InboxCreateOutcome, StoreError> {
    request
        .validate()
        .map_err(|e| StoreError::invalid(e.to_string()))?;
    let digest = digest_request(request)?;
    let tx = conn.transaction()?;
    let (sender, _tier, _approval) = caller.verified_worker(&tx)?.ok_or(StoreError::Forbidden)?;
    let worker = crate::access::require_active_worker(&tx, sender)?;
    if !crate::access::approved_claimant(&tx, &worker, &request.task_id)? {
        return Err(StoreError::NotFound);
    }
    let scope = IdempotencyScope::new("inbox.create", caller.idempotency_caller(), key);
    if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
        return Ok(InboxCreateOutcome {
            message: serde_json::from_str(&hit.response_json)?,
            event: None,
            replay: true,
            notification: None,
        });
    }
    let space_id = crate::task_row::load_task(&tx, &request.task_id)?.space_id;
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
        "INSERT INTO messages (id, space_id, sender_kind, sender_worker_id, task_id, markdown, \
         decision_json, mentions_json, deliveries_json, in_inbox, visibility, created_at_ms) \
         VALUES (?1, ?2, 'task', ?3, ?4, ?5, ?6, '[]', '[]', 1, 'inbox_only', ?7)",
        params![
            message.id,
            space_id.as_str(),
            sender.as_str(),
            message.task_id.as_str(),
            message.markdown,
            decision_json,
            now_ms
        ],
    )?;
    let notification = protocol::is_inbox_attention(&message)
        .then(|| protocol::EventOccurrence::inbox_attention(&message, space_id, now_ms));
    record_idempotency(
        &tx,
        scope,
        &digest,
        &serde_json::to_string(&message)?,
        now_ms,
    )?;
    tx.commit()?;
    Ok(InboxCreateOutcome {
        message,
        event: Some(changed_event(now_ms)),
        replay: false,
        notification,
    })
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
    if matches!(request, UpdateMessageRequest::Read(_)) && !matches!(caller, Coordinator::Admin(_))
    {
        return Err(StoreError::Forbidden);
    }
    let tx = conn.transaction()?;
    let mut message = load_message(&tx, id)?;
    match request {
        UpdateMessageRequest::Read(_) => {
            let scope = IdempotencyScope::new("inbox.update", caller.idempotency_caller(), key);
            if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
                return Ok((serde_json::from_str(&hit.response_json)?, None, true));
            }
            let changed = matches!(request, UpdateMessageRequest::Read(read) if *read != message.read_at_ms.is_some());
            if changed {
                if let UpdateMessageRequest::Read(read) = request {
                    message.read_at_ms = read.then_some(now_ms);
                    tx.execute(
                        "UPDATE messages SET read_at_ms=?1 WHERE id=?2",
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
            let Some((worker_id, tier, approval)) = caller.verified_worker(&tx)? else {
                return Err(StoreError::Forbidden);
            };
            if message.sender_worker_id != *worker_id {
                let is_global =
                    approval == protocol::WorkerApprovalStatus::Approved && tier.is_global();
                return Err(if is_global {
                    StoreError::Forbidden
                } else {
                    StoreError::NotFound
                });
            }
            if approval != protocol::WorkerApprovalStatus::Approved {
                return Err(StoreError::Forbidden);
            }
            let scope = IdempotencyScope::new("inbox.update", caller.idempotency_caller(), key);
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
                    "UPDATE messages SET withdrawn_at_ms=?1 WHERE id=?2",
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

/// Idempotency scope fixed at preflight, plus the durable responder attribution.
///
/// The scope is not derived from [`InboxResponder`]: `Admin` would otherwise collapse
/// every credential into one caller.
pub struct AnswerCommit {
    pub caller_scope: String,
    pub responder: InboxResponder,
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
    let scope = IdempotencyScope::new("inbox.answer", caller.idempotency_caller(), key);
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
    commit: AnswerCommit,
    id: &str,
    request: &AnswerMessageRequest,
    append_reply: TaskControlReply,
    now_ms: i64,
) -> Result<InboxMutation, StoreError> {
    let digest = digest_request(&(id, request))?;
    let tx = conn.transaction()?;
    let scope = IdempotencyScope::new("inbox.answer", &commit.caller_scope, key);
    let responder = commit.responder;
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
