use serde::Deserialize;

use super::{bounded_limit, parse_space};
use crate::chat::{CreateSpaceMessageRequest, SpaceMessageCursor};
use crate::id::{SpaceId, TaskId};
use crate::inbox::{AnswerMessageRequest, InboxChoice, InboxCursor, InboxDecision};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ChatPostArgs {
    pub space_id: String,
    pub message: String,
    pub from_task_id: Option<TaskId>,
    pub intent: Option<String>,
    #[serde(default)]
    pub choices: Vec<InboxChoice>,
    pub idempotency_key: Option<String>,
}

impl ChatPostArgs {
    pub fn into_request(
        self,
    ) -> Result<(SpaceId, CreateSpaceMessageRequest, Option<String>), String> {
        let space_id = parse_space(&self.space_id)?;
        let decision = match self.intent.as_deref().unwrap_or("notice") {
            "notice" => {
                if !self.choices.is_empty() {
                    return Err("choices requires intent decision".to_owned());
                }
                None
            }
            "decision" => {
                for choice in &self.choices {
                    if choice.id.trim().is_empty() || choice.label.trim().is_empty() {
                        return Err("a choice requires a nonblank id and label".to_owned());
                    }
                }
                Some(InboxDecision {
                    choices: self.choices,
                })
            }
            _ => return Err("intent must be notice or decision".to_owned()),
        };
        let request = CreateSpaceMessageRequest {
            markdown: self.message,
            from_task_id: self.from_task_id,
            decision,
        };
        Ok((space_id, request, self.idempotency_key))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ChatListArgs {
    pub space_id: String,
    pub limit: Option<u8>,
    pub before: Option<String>,
}

impl ChatListArgs {
    pub fn into_parts(self) -> Result<(SpaceId, Option<u8>, Option<SpaceMessageCursor>), String> {
        let space_id = parse_space(&self.space_id)?;
        bounded_limit(
            self.limit.map(usize::from),
            1,
            crate::chat::MAX_SPACE_MESSAGE_LIMIT,
            "limit",
        )?;
        let before = self
            .before
            .map(|raw| {
                SpaceMessageCursor::decode(&raw)
                    .ok_or_else(|| "before is not a Space Chat cursor this Hub issued".to_owned())
            })
            .transpose()?;
        Ok((space_id, self.limit, before))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ListMessagesArgs {
    pub limit: Option<u8>,
    pub cursor: Option<String>,
}

impl ListMessagesArgs {
    pub fn into_parts(self) -> Result<(Option<u8>, Option<InboxCursor>), String> {
        bounded_limit(
            self.limit.map(usize::from),
            1,
            crate::inbox::MAX_INBOX_LIMIT,
            "limit",
        )?;
        let cursor = self
            .cursor
            .map(|raw| {
                InboxCursor::decode(&raw)
                    .ok_or_else(|| "cursor is not a cursor this Hub issued".to_owned())
            })
            .transpose()?;
        Ok((self.limit, cursor))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct AnswerMessageArgs {
    pub message_id: String,
    pub choice_id: Option<String>,
    pub text: Option<String>,
    pub idempotency_key: Option<String>,
}

impl AnswerMessageArgs {
    pub fn into_parts(self) -> Result<(String, AnswerMessageRequest, Option<String>), String> {
        if !crate::is_message_id(&self.message_id) {
            return Err("message_id must be msg_ followed by 32 lowercase hex digits".to_owned());
        }
        let request = match (self.choice_id, self.text) {
            (Some(choice_id), None) => AnswerMessageRequest {
                choice_id: Some(choice_id),
                text: None,
            },
            (None, Some(text)) => AnswerMessageRequest {
                choice_id: None,
                text: Some(text),
            },
            _ => return Err("answer requires exactly one of choice_id or text".to_owned()),
        };
        Ok((self.message_id, request, self.idempotency_key))
    }
}
