//! Space Chat, shared Inbox, and coordinator Document tools.

use protocol::{
    AnswerMessageRequest, CreateSpaceMessageRequest, InboxChoice, InboxDecision,
    PutDocumentRequest, SpaceMessageCursor,
};
use serde::Deserialize;

use super::{
    bounded_limit, connect, hub, hub_idempotent, new_key_text, parse_space, text, validate_doc_id,
};
use crate::commands::Env;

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
    env: &Env<'_>,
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
    let key = args.idempotency_key.unwrap_or_else(new_key_text);
    let client = connect(env).await?;
    let message = hub_idempotent(
        client.create_space_message(&key, &space_id, &request).await,
        &key,
    )?;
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
    env: &Env<'_>,
    args: Result<ChatListArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let space_id = parse_space(&args.space_id)?;
    bounded_limit(args.limit.map(usize::from), 1, 50, "limit")?;
    let before = args
        .before
        .map(|raw| {
            SpaceMessageCursor::decode(&raw)
                .map(|cursor| cursor.encode())
                .ok_or_else(|| "before is not a Space Chat cursor this Hub issued".to_owned())
        })
        .transpose()?;
    let client = connect(env).await?;
    let page = hub(client
        .list_space_messages(&space_id, args.limit, before.as_deref())
        .await)?;
    text(&page)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ListMessagesArgs {
    limit: Option<u8>,
    cursor: Option<String>,
}

pub(super) async fn list_messages(
    env: &Env<'_>,
    args: Result<ListMessagesArgs, String>,
) -> Result<String, String> {
    let args = args?;
    bounded_limit(args.limit.map(usize::from), 1, 50, "limit")?;
    let client = connect(env).await?;
    let page = hub(client
        .list_messages(args.limit, args.cursor.as_deref())
        .await)?;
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
    env: &Env<'_>,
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
    let key = args.idempotency_key.unwrap_or_else(new_key_text);
    let client = connect(env).await?;
    let message = hub_idempotent(
        client
            .answer_message(&key, &args.message_id, &request)
            .await,
        &key,
    )?;
    text(&message)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ShowDocArgs {
    doc_id: String,
}

pub(super) async fn show_doc(
    env: &Env<'_>,
    args: Result<ShowDocArgs, String>,
) -> Result<String, String> {
    let args = args?;
    validate_doc_id(&args.doc_id)?;
    let client = connect(env).await?;
    text(&hub(client.get_document(&args.doc_id).await)?)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct UpdateDocArgs {
    doc_id: String,
    markdown: String,
    expected_revision: u64,
}

pub(super) async fn update_doc(
    env: &Env<'_>,
    args: Result<UpdateDocArgs, String>,
) -> Result<String, String> {
    let args = args?;
    validate_doc_id(&args.doc_id)?;
    let request = PutDocumentRequest {
        markdown: args.markdown,
        expected_revision: args.expected_revision,
    };
    let client = connect(env).await?;
    text(&hub(client.put_document(&args.doc_id, &request).await)?)
}
