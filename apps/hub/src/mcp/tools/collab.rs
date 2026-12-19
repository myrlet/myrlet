//! Space Chat, shared Inbox, and coordinator Document MCP tools.

use protocol::{
    AnswerMessageRequest, CreateSpaceMessageRequest, InboxChoice, InboxCursor, InboxDecision,
    PutDocumentRequest, SpaceMessageCursor,
};
use serde::Deserialize;

use super::{api, bounded_limit, coordinator, new_key, parse_space, store, text, validate_doc_id};
use crate::state::{now_ms, HubState};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ChatChoice {
    id: String,
    label: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ChatPostArgs {
    space_id: String,
    message: String,
    from_task_id: Option<protocol::TaskId>,
    intent: Option<String>,
    #[serde(default)]
    choices: Vec<ChatChoice>,
    idempotency_key: Option<String>,
}

pub(super) async fn chat_post(
    state: &HubState,
    args: Result<ChatPostArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let space_id = parse_space(&args.space_id)?;
    let decision = match args.intent.as_deref().unwrap_or("notice") {
        "notice" => {
            if !args.choices.is_empty() {
                return Err("choices requires intent decision".to_owned());
            }
            None
        }
        "decision" => {
            let mut choices = Vec::with_capacity(args.choices.len());
            for choice in args.choices {
                if choice.id.trim().is_empty() || choice.label.trim().is_empty() {
                    return Err("a choice requires a nonblank id and label".to_owned());
                }
                choices.push(InboxChoice {
                    id: choice.id,
                    label: choice.label,
                });
            }
            Some(InboxDecision { choices })
        }
        _ => return Err("intent must be notice or decision".to_owned()),
    };
    let request = CreateSpaceMessageRequest {
        markdown: args.message,
        from_task_id: args.from_task_id,
        decision,
    };
    let key = args.idempotency_key.unwrap_or_else(new_key);
    let message =
        crate::http::chat::create_space_message(state, coordinator(), key, space_id, request, None)
            .await
            .map_err(api)?;
    text(&message)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ChatListArgs {
    space_id: String,
    limit: Option<u8>,
    before: Option<String>,
}

pub(super) async fn chat_list(
    state: &HubState,
    args: Result<ChatListArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let space_id = parse_space(&args.space_id)?;
    bounded_limit(args.limit.map(usize::from), 1, 50, "limit")?;
    let before = args
        .before
        .map(|raw| {
            SpaceMessageCursor::decode(&raw)
                .ok_or_else(|| "before is not a Space Chat cursor this Hub issued".to_owned())
        })
        .transpose()?;
    let limit = args
        .limit
        .map(usize::from)
        .unwrap_or(protocol::DEFAULT_SPACE_MESSAGE_LIMIT);
    let page = store(
        state
            .store
            .space_message_list(coordinator(), space_id, limit, before)
            .await,
    )?;
    text(&page)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ListMessagesArgs {
    limit: Option<u8>,
    cursor: Option<String>,
}

pub(super) async fn list_messages(
    state: &HubState,
    args: Result<ListMessagesArgs, String>,
) -> Result<String, String> {
    let args = args?;
    bounded_limit(args.limit.map(usize::from), 1, 50, "limit")?;
    let cursor = args
        .cursor
        .map(|raw| {
            InboxCursor::decode(&raw)
                .ok_or_else(|| "cursor is not a cursor this Hub issued".to_owned())
        })
        .transpose()?;
    let limit = args
        .limit
        .map(usize::from)
        .unwrap_or(protocol::DEFAULT_INBOX_LIMIT);
    let page = store(state.store.inbox_list(coordinator(), limit, cursor).await)?;
    text(&page)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct AnswerMessageArgs {
    message_id: String,
    choice_id: Option<String>,
    text: Option<String>,
    idempotency_key: Option<String>,
}

pub(super) async fn answer_message(
    state: &HubState,
    args: Result<AnswerMessageArgs, String>,
) -> Result<String, String> {
    let args = args?;
    if !protocol::is_message_id(&args.message_id) {
        return Err("message_id must be msg_ followed by 32 lowercase hex digits".to_owned());
    }
    let request = match (args.choice_id, args.text) {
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
    let key = args.idempotency_key.unwrap_or_else(new_key);
    let message = crate::http::inbox::answer_message_in_process(
        state,
        coordinator(),
        key,
        args.message_id,
        request,
        None,
    )
    .await
    .map_err(api)?;
    text(&message)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ShowDocArgs {
    doc_id: String,
}

pub(super) async fn show_doc(
    state: &HubState,
    args: Result<ShowDocArgs, String>,
) -> Result<String, String> {
    let args = args?;
    validate_doc_id(&args.doc_id)?;
    let document = store(state.store.get_document(args.doc_id, coordinator()).await)?;
    text(&document)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct UpdateDocArgs {
    doc_id: String,
    markdown: String,
    expected_revision: u64,
}

pub(super) async fn update_doc(
    state: &HubState,
    args: Result<UpdateDocArgs, String>,
) -> Result<String, String> {
    let args = args?;
    validate_doc_id(&args.doc_id)?;
    let request = PutDocumentRequest {
        markdown: args.markdown,
        expected_revision: args.expected_revision,
    };
    let document = store(
        state
            .store
            .put_document(args.doc_id, request, coordinator(), now_ms())
            .await,
    )?;
    text(&document)
}
