//! Shared mapping for the unified `messages` table used by Space Chat and the shared
//! Operator Inbox. Both views read the same row shape and filter it differently.

use protocol::{
    InboxAnswer, InboxDecision, InboxMessage, InboxResponder, MessageDelivery, MessageSenderKind,
    MessageVisibility, SpaceMessage, TaskControlReply,
};
use rusqlite::Row;

use crate::error::{stored_id, StoreError};

/// One unified message row plus its optional one-shot answer.
#[derive(Debug, Clone)]
pub(crate) struct StoredMessage {
    pub id: String,
    pub space_id: protocol::SpaceId,
    pub sender_kind: MessageSenderKind,
    pub sender_worker_id: Option<protocol::WorkerId>,
    pub task_id: Option<protocol::TaskId>,
    pub markdown: String,
    pub created_at_ms: i64,
    pub read_at_ms: Option<i64>,
    pub decision: Option<InboxDecision>,
    pub withdrawn_at_ms: Option<i64>,
    pub mentions: Vec<String>,
    pub deliveries: Vec<MessageDelivery>,
    pub in_inbox: bool,
    pub visibility: MessageVisibility,
    pub answer: Option<InboxAnswer>,
}

/// Shared projection for every read of one unified message row.
pub(crate) const MESSAGE_SELECT: &str = "SELECT m.id AS id, m.space_id AS space_id, \
    m.sender_kind AS sender_kind, m.sender_worker_id AS sender_worker_id, \
    m.task_id AS task_id, m.markdown AS markdown, m.created_at_ms AS created_at_ms, \
    m.read_at_ms AS read_at_ms, m.decision_json AS decision_json, \
    m.withdrawn_at_ms AS withdrawn_at_ms, m.mentions_json AS mentions_json, \
    m.deliveries_json AS deliveries_json, m.in_inbox AS in_inbox, \
    m.visibility AS visibility, a.message_id AS answer_message_id, \
    a.choice_id AS answer_choice_id, a.text AS answer_text, \
    a.responder_kind AS answer_responder_kind, \
    a.responder_worker_id AS answer_responder_worker_id, \
    a.answered_at_ms AS answer_answered_at_ms, a.append_json AS answer_append_json \
    FROM messages m LEFT JOIN inbox_answers a ON a.message_id = m.id";

fn decode_json<T: serde::de::DeserializeOwned>(
    raw: &str,
    column: &'static str,
) -> rusqlite::Result<T> {
    serde_json::from_str(raw).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            0,
            rusqlite::types::Type::Text,
            Box::new(StoredJsonError { column, error }),
        )
    })
}

#[derive(Debug)]
struct StoredJsonError {
    column: &'static str,
    error: serde_json::Error,
}

impl std::fmt::Display for StoredJsonError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "stored message {}: {}", self.column, self.error)
    }
}

impl std::error::Error for StoredJsonError {}

fn corrupt(column: &'static str, message: impl Into<String>) -> rusqlite::Error {
    rusqlite::Error::InvalidParameterName(format!("stored message {}: {}", column, message.into()))
}

fn parse_sender_kind(raw: String) -> rusqlite::Result<MessageSenderKind> {
    MessageSenderKind::parse(&raw)
        .ok_or_else(|| corrupt("sender_kind", format!("unknown sender kind {raw}")))
}

fn parse_visibility(raw: String) -> rusqlite::Result<MessageVisibility> {
    MessageVisibility::parse(&raw)
        .ok_or_else(|| corrupt("visibility", format!("unknown visibility {raw}")))
}

fn optional_id<T: TryFrom<String, Error = protocol::InvalidId>>(
    column: &'static str,
    raw: Option<String>,
) -> rusqlite::Result<Option<T>> {
    raw.map(|value| stored_id(column, value)).transpose()
}

/// Decode one unified message row from [`MESSAGE_SELECT`].
pub(crate) fn message_row(row: &Row<'_>) -> rusqlite::Result<StoredMessage> {
    let decision_json: Option<String> = row.get("decision_json")?;
    let decision = decision_json
        .as_deref()
        .map(|raw| decode_json::<InboxDecision>(raw, "decision_json"))
        .transpose()?;
    let mentions_json: String = row.get("mentions_json")?;
    let mentions = decode_json::<Vec<String>>(&mentions_json, "mentions_json")?;
    let deliveries_json: String = row.get("deliveries_json")?;
    let deliveries = decode_json::<Vec<MessageDelivery>>(&deliveries_json, "deliveries_json")?;
    let answer_message_id: Option<String> = row.get("answer_message_id")?;
    let answer = if answer_message_id.is_some() {
        let responder_kind: String = row.get("answer_responder_kind")?;
        let responder_worker_id: Option<String> = row.get("answer_responder_worker_id")?;
        let answered_by = match (responder_kind.as_str(), responder_worker_id) {
            ("admin", None) => InboxResponder::Admin,
            ("worker", Some(worker_id)) => InboxResponder::Worker {
                worker_id: stored_id("inbox_answers.responder_worker_id", worker_id)?,
            },
            _ => return Err(corrupt("answer_responder", "invalid responder attribution")),
        };
        let append_json: String = row.get("answer_append_json")?;
        Some(InboxAnswer {
            choice_id: row.get("answer_choice_id")?,
            text: row.get("answer_text")?,
            answered_by,
            answered_at_ms: row.get("answer_answered_at_ms")?,
            append_result: decode_json::<TaskControlReply>(&append_json, "answer_append_json")?,
        })
    } else {
        None
    };
    Ok(StoredMessage {
        id: row.get("id")?,
        space_id: protocol::SpaceId::new(row.get::<_, String>("space_id")?),
        sender_kind: parse_sender_kind(row.get("sender_kind")?)?,
        sender_worker_id: optional_id("messages.sender_worker_id", row.get("sender_worker_id")?)?,
        task_id: optional_id("messages.task_id", row.get("task_id")?)?,
        markdown: row.get("markdown")?,
        created_at_ms: row.get("created_at_ms")?,
        read_at_ms: row.get("read_at_ms")?,
        decision,
        withdrawn_at_ms: row.get("withdrawn_at_ms")?,
        mentions,
        deliveries,
        in_inbox: row.get::<_, i64>("in_inbox")? != 0,
        visibility: parse_visibility(row.get("visibility")?)?,
        answer,
    })
}

impl StoredMessage {
    /// Convert one inbox-visible row to the compatible shared Inbox DTO.
    pub(crate) fn into_inbox(self) -> Result<InboxMessage, StoreError> {
        if self.sender_kind != MessageSenderKind::Task {
            return Err(StoreError::internal("Inbox message is not task-originated"));
        }
        let (Some(sender_worker_id), Some(task_id)) = (self.sender_worker_id, self.task_id) else {
            return Err(StoreError::internal(
                "Inbox message lacks its task or worker attribution",
            ));
        };
        Ok(InboxMessage {
            id: self.id,
            sender_worker_id,
            task_id,
            markdown: self.markdown,
            created_at_ms: self.created_at_ms,
            read_at_ms: self.read_at_ms,
            decision: self.decision,
            answer: self.answer,
            withdrawn_at_ms: self.withdrawn_at_ms,
        })
    }

    /// Convert one unified row to the Space Chat DTO.
    pub(crate) fn into_space(self) -> SpaceMessage {
        SpaceMessage {
            id: self.id,
            space_id: self.space_id,
            sender_kind: self.sender_kind,
            sender_worker_id: self.sender_worker_id,
            task_id: self.task_id,
            markdown: self.markdown,
            created_at_ms: self.created_at_ms,
            decision: self.decision,
            answer: self.answer,
            withdrawn_at_ms: self.withdrawn_at_ms,
            mentions: self.mentions,
            deliveries: self.deliveries,
            in_inbox: self.in_inbox,
            visibility: self.visibility,
        }
    }
}
