//! Bounded Owner brief: snapshot, documents, Space Chat heads, and a time-boxed Inbox scan.

use std::time::Duration;

use protocol::{
    build_owner_brief, Document, DocumentSlot, InboxCursor, OwnerBriefArgs, OwnerBriefInboxScan,
    OwnerBriefInboxStep, SpaceMessage, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
    OWNER_BRIEF_INBOX_TIME_BUDGET_MS,
};
use tokio::time::Instant;

use super::super::{api, store, text};
use crate::state::HubState;

pub(in crate::mcp::tools) async fn owner_brief(
    state: &HubState,
    args: Result<OwnerBriefArgs, String>,
) -> Result<String, String> {
    let inbox_cursor = args?.into_cursor()?;
    let snapshot = crate::http::events::snapshot_read(state)
        .await
        .map_err(api)?;
    let spaces = store(state.store.list_spaces().await)?;

    let mut inbox = OwnerBriefInboxScan::new();
    let mut inbox_cursor = inbox_cursor;
    let mut inbox_cursor_text = inbox_cursor.as_ref().map(InboxCursor::encode);
    let started = Instant::now();
    let mut first_page = true;
    loop {
        if !first_page
            && started.elapsed() >= Duration::from_millis(OWNER_BRIEF_INBOX_TIME_BUDGET_MS)
        {
            inbox.stop_with_cursor(inbox_cursor_text);
            break;
        }
        first_page = false;
        let page = store(
            state
                .store
                .inbox_list(
                    super::super::scoped_coordinator()?,
                    MAX_INBOX_LIMIT,
                    inbox_cursor,
                )
                .await,
        )?;
        let next_cursor_text = page.next_cursor;
        let next_cursor = next_cursor_text
            .as_deref()
            .map(|cursor| {
                InboxCursor::decode(cursor)
                    .ok_or_else(|| "the Hub returned a malformed Inbox cursor".to_owned())
            })
            .transpose()?;
        match inbox.ingest_page(
            inbox_cursor_text.as_deref(),
            page.messages,
            next_cursor_text.clone(),
        ) {
            OwnerBriefInboxStep::Continue => {
                let Some(next_cursor) = next_cursor else {
                    break;
                };
                inbox_cursor = Some(next_cursor);
                inbox_cursor_text = next_cursor_text;
            }
            OwnerBriefInboxStep::Done | OwnerBriefInboxStep::Truncated => break,
        }
    }
    let pending_inbox = inbox.finish();

    let mut documents: Vec<Document> = Vec::with_capacity(spaces.spaces.len() * 2);
    let mut space_messages: Vec<SpaceMessage> = Vec::new();
    for space in &spaces.spaces {
        for slot in [
            DocumentSlot::SpaceMemory(space.id.clone()),
            DocumentSlot::SpaceBoard(space.id.clone()),
        ] {
            documents.push(store(
                state
                    .store
                    .get_document(slot.id(), super::super::scoped_coordinator()?)
                    .await,
            )?);
        }
        let page = store(
            state
                .store
                .space_message_list(
                    super::super::scoped_coordinator()?,
                    space.id.clone(),
                    MAX_SPACE_MESSAGE_LIMIT,
                    None,
                )
                .await,
        )?;
        space_messages.extend(page.messages);
    }

    let brief = build_owner_brief(
        snapshot.generated_at_ms,
        &snapshot,
        &spaces.spaces,
        &documents,
        &space_messages,
        pending_inbox,
    );
    text(&brief)
}
