//! Space Chat persistence over the unified `messages` table. Authorization, deterministic
//! mention resolution, the two filtered views, and idempotent persistence live here; the
//! Hub handler owns the live `append` relay and the lightweight in-memory ping-pong guard.

use std::collections::HashSet;

use protocol::{
    CreateSpaceMessageRequest, InboxDecision, MentionTarget, MessageDelivery,
    MessageDeliveryOutcome, MessageSenderKind, MessageVisibility, SpaceAccessLevel, SpaceId,
    SpaceMessage, SpaceMessageCursor, SpaceMessagePage, TaskHandle, TaskId, TaskStatus, WorkerId,
    MAX_SPACE_MESSAGE_LIMIT,
};
use rusqlite::{params, types::Value, Connection, OptionalExtension};

use crate::access::Coordinator;
use crate::error::{stored_id, StoreError};
use crate::idempotency::{check_idempotency, digest_request, record_idempotency, IdempotencyScope};

/// Verified sender provenance fixed by preflight before any Append is relayed.
#[derive(Debug, Clone)]
pub struct SpaceMessageSender {
    pub kind: MessageSenderKind,
    pub worker_id: Option<WorkerId>,
    pub task_id: Option<TaskId>,
    pub handle: Option<TaskHandle>,
}

/// One mention resolution ready for the Hub relay phase.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MentionResolution {
    Immediate {
        target: String,
        outcome: MessageDeliveryOutcome,
    },
    LiveTask {
        target: String,
        task_id: TaskId,
    },
}

/// Authorized Space Chat creation plan before any live Append is sent.
#[derive(Debug, Clone)]
pub struct SpaceMessagePreflight {
    pub message_id: String,
    pub request_digest: String,
    pub sender: SpaceMessageSender,
    pub space_id: SpaceId,
    pub markdown: String,
    pub decision: Option<InboxDecision>,
    pub mentions: Vec<String>,
    pub in_inbox: bool,
    pub resolutions: Vec<MentionResolution>,
}

/// Result of checking a Space Chat create before relaying anything.
pub enum SpaceMessagePreparation {
    Replay(SpaceMessage),
    Ready(SpaceMessagePreflight),
}

fn authorize_sender(
    conn: &Connection,
    caller: &Coordinator,
    space_id: &SpaceId,
    request: &CreateSpaceMessageRequest,
) -> Result<SpaceMessageSender, StoreError> {
    let verified = caller.verified_worker(conn)?;
    if let Some(task_id) = &request.from_task_id {
        let Some((worker_id, _tier, _approval)) = verified else {
            return Err(StoreError::Forbidden);
        };
        let row = crate::task_row::load_task(conn, task_id)?;
        if row.space_id != *space_id {
            return Err(StoreError::NotFound);
        }
        let approved = crate::access::require_active_worker(conn, worker_id)?.approval
            == protocol::WorkerApprovalStatus::Approved;
        if !approved {
            return Err(StoreError::NotFound);
        }
        let active_claim: bool = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM task_claims \
             WHERE task_id = ?1 AND worker_id = ?2 AND released_at_ms IS NULL)",
            params![task_id.as_str(), worker_id.as_str()],
            |row| row.get(0),
        )?;
        if !active_claim || !row.status.is_claimed() {
            return Err(StoreError::NotFound);
        }
        if !crate::grants::has_access(conn, worker_id, space_id, SpaceAccessLevel::Collaborate)? {
            return Err(StoreError::SpaceAccessDenied);
        }
        return Ok(SpaceMessageSender {
            kind: MessageSenderKind::Task,
            worker_id: Some(worker_id.clone()),
            task_id: Some(task_id.clone()),
            handle: row.handle,
        });
    }
    match verified {
        None => {
            crate::space::get_space(conn, space_id)?;
            Ok(SpaceMessageSender {
                kind: MessageSenderKind::Admin,
                worker_id: None,
                task_id: None,
                handle: None,
            })
        }
        Some((worker_id, tier, approval)) => {
            if approval != protocol::WorkerApprovalStatus::Approved || !tier.is_global() {
                return Err(StoreError::Forbidden);
            }
            crate::space::get_space(conn, space_id)?;
            Ok(SpaceMessageSender {
                kind: MessageSenderKind::Owner,
                worker_id: Some(worker_id.clone()),
                task_id: None,
                handle: None,
            })
        }
    }
}

// Match the partial unique index so only misses need to search history.
const ACTIVE_HANDLE_SQL: &str = "SELECT id, status FROM tasks WHERE space_id = ?1 AND handle = ?2
    AND status NOT IN ('finished', 'failed', 'cancelled')";

// Match the partial descending index so the newest live Role Task needs no temporary sort.
const LIVE_ROLE_MENTION_SQL: &str = "SELECT id FROM tasks WHERE space_id = ?1 \
     AND json_extract(definition_json, '$.role') = ?2 \
     AND status IN ('running', 'idle') \
     ORDER BY updated_at_ms DESC, created_at_ms DESC, id DESC LIMIT 1";

fn resolve_mention(
    conn: &Connection,
    space_id: &SpaceId,
    sender_is_task: bool,
    mention: &MentionTarget,
) -> Result<MentionResolution, StoreError> {
    let target = mention.target();
    match mention {
        MentionTarget::Owner | MentionTarget::Admin => Ok(MentionResolution::Immediate {
            target,
            outcome: if sender_is_task {
                MessageDeliveryOutcome::Inbox
            } else {
                MessageDeliveryOutcome::Attention
            },
        }),
        MentionTarget::Task(task_id) => {
            let found: Option<(String, Option<String>)> = conn
                .query_row(
                    "SELECT space_id, status FROM tasks WHERE id = ?1",
                    params![task_id.as_str()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            let Some((task_space, raw_status)) = found else {
                return Ok(MentionResolution::Immediate {
                    target,
                    outcome: MessageDeliveryOutcome::Rejected,
                });
            };
            if task_space != space_id.as_str() {
                return Ok(MentionResolution::Immediate {
                    target,
                    outcome: MessageDeliveryOutcome::Rejected,
                });
            }
            Ok(classify_status(
                target,
                task_id.clone(),
                raw_status.as_deref(),
            ))
        }
        MentionTarget::Handle(handle) => {
            let lookup = |sql: &str| {
                conn.query_row(sql, params![space_id.as_str(), handle.as_str()], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                })
                .optional()
            };
            let found = match lookup(ACTIVE_HANDLE_SQL)? {
                Some(active) => Some(active),
                None => lookup(
                    "SELECT id, status FROM tasks WHERE space_id = ?1 AND handle = ?2 \
                     ORDER BY created_at_ms DESC, id DESC LIMIT 1",
                )?,
            };
            let Some((raw_id, raw_status)) = found else {
                return Ok(MentionResolution::Immediate {
                    target,
                    outcome: MessageDeliveryOutcome::Rejected,
                });
            };
            let task_id = stored_id::<TaskId>("tasks.id", raw_id)?;
            Ok(classify_status(target, task_id, raw_status.as_deref()))
        }
        MentionTarget::Role(role) => {
            let found: Option<String> = conn
                .query_row(
                    LIVE_ROLE_MENTION_SQL,
                    params![space_id.as_str(), role.as_str()],
                    |row| row.get(0),
                )
                .optional()?;
            let Some(raw_id) = found else {
                return Ok(MentionResolution::Immediate {
                    target,
                    outcome: MessageDeliveryOutcome::Rejected,
                });
            };
            let task_id = stored_id::<TaskId>("tasks.id", raw_id)?;
            Ok(MentionResolution::LiveTask { target, task_id })
        }
    }
}

fn classify_status(target: String, task_id: TaskId, raw_status: Option<&str>) -> MentionResolution {
    let status = raw_status.and_then(TaskStatus::parse);
    match status {
        Some(status) if status.is_terminal() => MentionResolution::Immediate {
            target,
            outcome: MessageDeliveryOutcome::SkippedFinished,
        },
        Some(status) if status.is_claimed() => MentionResolution::LiveTask { target, task_id },
        _ => MentionResolution::Immediate {
            target,
            outcome: MessageDeliveryOutcome::Rejected,
        },
    }
}

/// Stable opaque message ID for one Space Chat create operation.
///
/// Deriving it from the caller-scoped idempotency scope keeps the message ID and every
/// mention's deterministic `chat_<message_id>_<target_id>` request ID stable across a timeout
/// retry, even after a Hub restart or a detached task that never committed its idempotency
/// row. The caller-scoped idempotency record still owns the committed response replay.
fn deterministic_message_id(caller: &str, key: &str) -> String {
    let seed = format!("space_message.create:{}:{caller}:{key}", caller.len());
    let digest = protocol::sha256_hex(seed.as_bytes());
    format!("msg_{}", &digest[..32])
}

// A retained message outlives its idempotency row. Walk a stable chain of candidates
// under the caller-key gate so an uncommitted retry still relays the same request ID.
fn available_message_id(conn: &Connection, caller: &str, key: &str) -> Result<String, StoreError> {
    let mut id = deterministic_message_id(caller, key);
    let mut occupied = conn.prepare("SELECT EXISTS(SELECT 1 FROM messages WHERE id = ?1)")?;
    while occupied.query_row([&id], |row| row.get::<_, bool>(0))? {
        let digest = protocol::sha256_hex(format!("space_message.next:{id}").as_bytes());
        id = format!("msg_{}", &digest[..32]);
    }
    Ok(id)
}

/// Authorize, check idempotency, and resolve deterministic mentions for one new message.
pub(crate) fn preflight(
    conn: &mut Connection,
    key: &str,
    caller: &Coordinator,
    space_id: &SpaceId,
    request: &CreateSpaceMessageRequest,
) -> Result<SpaceMessagePreparation, StoreError> {
    request
        .validate()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let digest = digest_request(&(space_id, request))?;
    let tx = conn.transaction()?;
    let sender = authorize_sender(&tx, caller, space_id, request)?;
    if request.decision.is_some() && sender.kind != MessageSenderKind::Task {
        return Err(StoreError::invalid(
            "a decision request requires a task sender",
        ));
    }
    let parsed = request
        .mentions()
        .map_err(|error| StoreError::invalid(error.to_string()))?;
    let scope = IdempotencyScope::new("space_message.create", caller.idempotency_caller(), key);
    if let Some(hit) = check_idempotency(&tx, scope, &digest)? {
        let message: SpaceMessage = serde_json::from_str(&hit.response_json)?;
        return Ok(SpaceMessagePreparation::Replay(message));
    }
    let message_id = available_message_id(&tx, caller.idempotency_caller(), key)?;
    let mentions = parsed.iter().map(MentionTarget::target).collect::<Vec<_>>();
    let has_owner_or_admin = protocol::mentions_include_owner_or_admin(&mentions);
    let in_inbox = sender.kind == MessageSenderKind::Task
        && (request.decision.is_some() || has_owner_or_admin);
    let mut seen_live_tasks = HashSet::new();
    let mut resolutions = Vec::with_capacity(parsed.len());
    for mention in &parsed {
        let mut resolution = resolve_mention(
            &tx,
            space_id,
            sender.kind == MessageSenderKind::Task,
            mention,
        )?;
        if let MentionResolution::LiveTask { target, task_id } = &resolution {
            if !seen_live_tasks.insert(task_id.clone()) {
                resolution = MentionResolution::Immediate {
                    target: target.clone(),
                    outcome: MessageDeliveryOutcome::Rejected,
                };
            }
        }
        resolutions.push(resolution);
    }
    tx.commit()?;
    Ok(SpaceMessagePreparation::Ready(SpaceMessagePreflight {
        message_id,
        request_digest: digest,
        sender,
        space_id: space_id.clone(),
        markdown: request.markdown.clone(),
        decision: request.decision.clone(),
        mentions,
        in_inbox,
        resolutions,
    }))
}

/// Persist one Space Chat message with its delivery receipts and idempotency response.
pub(crate) fn record(
    conn: &mut Connection,
    key: &str,
    caller: &Coordinator,
    plan: SpaceMessagePreflight,
    deliveries: Vec<MessageDelivery>,
    now_ms: i64,
) -> Result<(SpaceMessage, Option<protocol::HubEventEnvelope>, bool), StoreError> {
    let digest = plan.request_digest.clone();
    let tx = conn.transaction()?;
    let scope = IdempotencyScope::new("space_message.create", caller.idempotency_caller(), key);
    if let Some(hit) = check_idempotency(&tx, scope.clone(), &digest)? {
        return Ok((serde_json::from_str(&hit.response_json)?, None, true));
    }
    let decision_json = plan
        .decision
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let mentions_json = serde_json::to_string(&plan.mentions)?;
    let deliveries_json = serde_json::to_string(&deliveries)?;
    tx.execute(
        "INSERT INTO messages (id, space_id, sender_kind, sender_worker_id, task_id, markdown, \
         decision_json, mentions_json, deliveries_json, in_inbox, visibility, created_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'space', ?11)",
        params![
            plan.message_id,
            plan.space_id.as_str(),
            plan.sender.kind.as_str(),
            plan.sender.worker_id.as_ref().map(WorkerId::as_str),
            plan.sender.task_id.as_ref().map(TaskId::as_str),
            plan.markdown,
            decision_json,
            mentions_json,
            deliveries_json,
            i64::from(plan.in_inbox),
            now_ms,
        ],
    )?;
    let message = SpaceMessage {
        id: plan.message_id,
        space_id: plan.space_id,
        sender_kind: plan.sender.kind,
        sender_worker_id: plan.sender.worker_id,
        task_id: plan.sender.task_id,
        markdown: plan.markdown,
        created_at_ms: now_ms,
        decision: plan.decision,
        answer: None,
        withdrawn_at_ms: None,
        mentions: plan.mentions,
        deliveries,
        in_inbox: plan.in_inbox,
        visibility: MessageVisibility::Space,
    };
    let owner_attention = protocol::mentions_owner_or_admin(&message);
    record_idempotency(
        &tx,
        scope,
        &digest,
        &serde_json::to_string(&message)?,
        now_ms,
    )?;
    tx.commit()?;
    let event = (plan.in_inbox || owner_attention).then(|| crate::inbox::changed_event(now_ms));
    Ok((message, event, false))
}

pub(crate) const SPACE_MESSAGE_FILTER: &str = "m.space_id = ? AND m.visibility = 'space'";

/// Bounded, newest-first Space Chat page for callers with Space access.
pub(crate) fn list_space_messages(
    conn: &Connection,
    caller: &Coordinator,
    space_id: &SpaceId,
    limit: usize,
    before: Option<SpaceMessageCursor>,
) -> Result<SpaceMessagePage, StoreError> {
    if !(1..=MAX_SPACE_MESSAGE_LIMIT).contains(&limit) {
        return Err(StoreError::invalid("invalid Space message page size"));
    }
    if let Some((worker_id, tier, approval)) = caller.verified_worker(conn)? {
        if (approval != protocol::WorkerApprovalStatus::Approved || !tier.is_global())
            && !crate::grants::has_access(conn, worker_id, space_id, SpaceAccessLevel::Read)?
        {
            return Err(StoreError::NotFound);
        }
    }
    crate::space::get_space(conn, space_id)?;
    let (messages, next_cursor) = crate::inbox::message_page(
        conn,
        SPACE_MESSAGE_FILTER,
        vec![Value::Text(space_id.as_str().to_owned())],
        limit,
        before.map(|cursor| (cursor.created_at_ms, cursor.id)),
        |row| Ok(row.into_space()),
        |message| {
            SpaceMessageCursor {
                created_at_ms: message.created_at_ms,
                id: message.id.clone(),
            }
            .encode()
        },
    )?;
    Ok(SpaceMessagePage {
        messages,
        next_cursor,
    })
}

#[cfg(test)]
mod tests {
    use super::{deterministic_message_id, Connection, ACTIVE_HANDLE_SQL, LIVE_ROLE_MENTION_SQL};

    #[test]
    fn chat_message_id_is_scoped_to_caller_and_idempotency_key() {
        let id = deterministic_message_id("admin", "retry-key");
        assert!(protocol::is_message_id(&id), "{id}");
        assert_eq!(id, deterministic_message_id("admin", "retry-key"));
        assert_ne!(id, deterministic_message_id("admin", "other-key"));
        assert_ne!(
            id,
            deterministic_message_id("0000000000000000", "retry-key")
        );
    }

    #[test]
    fn active_handle_lookup_seeks_the_partial_index() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let plan =
            crate::query_plan::explain(&conn, &format!("EXPLAIN QUERY PLAN {ACTIVE_HANDLE_SQL}"))
                .unwrap()
                .join("\n");
        assert!(
            plan.contains("SEARCH tasks USING INDEX idx_tasks_space_active_handle"),
            "{plan}"
        );
        assert!(plan.contains("space_id=? AND handle=?"), "{plan}");
        assert!(
            !plan.contains("SCAN tasks") && !plan.contains("TEMP B-TREE"),
            "{plan}"
        );
    }

    #[test]
    fn live_role_mention_lookup_seeks_the_partial_order_index() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::initialize(&conn, false).unwrap();
        let plan = crate::query_plan::explain(
            &conn,
            &format!("EXPLAIN QUERY PLAN {LIVE_ROLE_MENTION_SQL}"),
        )
        .unwrap()
        .join("\n");
        assert!(
            plan.contains("SEARCH tasks USING INDEX idx_tasks_space_live_role"),
            "{plan}"
        );
        assert!(
            plan.contains("space_id=? AND <expr>=?"),
            "the Space and Role predicates must seek the index: {plan}"
        );
        assert!(
            !plan.contains("SCAN tasks") && !plan.contains("TEMP B-TREE"),
            "{plan}"
        );
    }
}
