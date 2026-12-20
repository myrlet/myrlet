//! Space Chat, shared Inbox, and coordinator Document tools.

use crate::commands::Env;
use protocol::{
    validate_doc_id, AnswerMessageArgs, ChatListArgs, ChatPostArgs, ListMessagesArgs, ShowDocArgs,
    UpdateDocArgs,
};

use super::{connect, hub, hub_idempotent, new_key_text, text};

pub(super) async fn chat_post(
    env: &Env<'_>,
    args: Result<ChatPostArgs, String>,
) -> Result<String, String> {
    let (space_id, request, key) = args?.into_request()?;
    let key = key.unwrap_or_else(new_key_text);
    let client = connect(env).await?;
    let message = hub_idempotent(
        client.create_space_message(&key, &space_id, &request).await,
        &key,
    )?;
    text(&message)
}

pub(super) async fn chat_list(
    env: &Env<'_>,
    args: Result<ChatListArgs, String>,
) -> Result<String, String> {
    let (space_id, limit, before) = args?.into_parts()?;
    let before = before.map(|cursor| cursor.encode());
    let client = connect(env).await?;
    let page = hub(client
        .list_space_messages(&space_id, limit, before.as_deref())
        .await)?;
    text(&page)
}

pub(super) async fn list_messages(
    env: &Env<'_>,
    args: Result<ListMessagesArgs, String>,
) -> Result<String, String> {
    let (limit, cursor) = args?.into_parts()?;
    let cursor = cursor.map(|cursor| cursor.encode());
    let client = connect(env).await?;
    let page = hub(client.list_messages(limit, cursor.as_deref()).await)?;
    text(&page)
}

pub(super) async fn answer_message(
    env: &Env<'_>,
    args: Result<AnswerMessageArgs, String>,
) -> Result<String, String> {
    let (message_id, request, key) = args?.into_parts()?;
    let key = key.unwrap_or_else(new_key_text);
    let client = connect(env).await?;
    let message = hub_idempotent(
        client.answer_message(&key, &message_id, &request).await,
        &key,
    )?;
    text(&message)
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

pub(super) async fn update_doc(
    env: &Env<'_>,
    args: Result<UpdateDocArgs, String>,
) -> Result<String, String> {
    let (doc_id, request) = args?.into_request()?;
    let client = connect(env).await?;
    text(&hub(client.put_document(&doc_id, &request).await)?)
}
