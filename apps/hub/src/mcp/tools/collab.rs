//! Space Chat, shared Inbox, and coordinator Document MCP tools.

use crate::state::{now_ms, HubState};
use protocol::{
    validate_doc_id, AnswerMessageArgs, ChatListArgs, ChatPostArgs, ListMessagesArgs, ShowDocArgs,
    UpdateDocArgs,
};

use super::{api, new_key, scoped_coordinator, store, text};

pub(super) async fn chat_post(
    state: &HubState,
    args: Result<ChatPostArgs, String>,
) -> Result<String, String> {
    let (space_id, request, key) = args?.into_request()?;
    let key = key.unwrap_or_else(new_key);
    let message = crate::http::chat::create_space_message(
        state,
        scoped_coordinator()?,
        key,
        space_id,
        request,
        None,
    )
    .await
    .map_err(api)?;
    text(&message)
}

pub(super) async fn chat_list(
    state: &HubState,
    args: Result<ChatListArgs, String>,
) -> Result<String, String> {
    let (space_id, limit, before) = args?.into_parts()?;
    let limit = limit
        .map(usize::from)
        .unwrap_or(protocol::DEFAULT_SPACE_MESSAGE_LIMIT);
    let page = store(
        state
            .store
            .space_message_list(scoped_coordinator()?, space_id, limit, before)
            .await,
    )?;
    text(&page)
}

pub(super) async fn list_messages(
    state: &HubState,
    args: Result<ListMessagesArgs, String>,
) -> Result<String, String> {
    let (limit, cursor) = args?.into_parts()?;
    let limit = limit
        .map(usize::from)
        .unwrap_or(protocol::DEFAULT_INBOX_LIMIT);
    let page = store(
        state
            .store
            .inbox_list(scoped_coordinator()?, limit, cursor)
            .await,
    )?;
    text(&page)
}

pub(super) async fn answer_message(
    state: &HubState,
    args: Result<AnswerMessageArgs, String>,
) -> Result<String, String> {
    let (message_id, request, key) = args?.into_parts()?;
    let key = key.unwrap_or_else(new_key);
    let message = crate::http::inbox::answer_message_in_process(
        state,
        scoped_coordinator()?,
        key,
        message_id,
        request,
        None,
    )
    .await
    .map_err(api)?;
    text(&message)
}

pub(super) async fn show_doc(
    state: &HubState,
    args: Result<ShowDocArgs, String>,
) -> Result<String, String> {
    let args = args?;
    validate_doc_id(&args.doc_id)?;
    let document = store(
        state
            .store
            .get_document(args.doc_id, scoped_coordinator()?)
            .await,
    )?;
    text(&document)
}

pub(super) async fn update_doc(
    state: &HubState,
    args: Result<UpdateDocArgs, String>,
) -> Result<String, String> {
    let (doc_id, request) = args?.into_request()?;
    let document = store(
        state
            .store
            .put_document(doc_id, request, scoped_coordinator()?, now_ms())
            .await,
    )?;
    text(&document)
}
