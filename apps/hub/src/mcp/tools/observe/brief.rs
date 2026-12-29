//! Bounded Owner brief: snapshot, documents, Space Chat heads, and a time-boxed Inbox scan.

use std::time::Duration;

use protocol::{
    build_owner_brief_projected, DocumentMetadata, DocumentSlot, InboxCursor, OwnerBriefArgs,
    OwnerBriefInboxScan, OwnerBriefInboxStep, OwnerBriefMentionCursor, OwnerBriefMentionPageStep,
    OwnerBriefMentionScan, SpaceId, SpaceMessageCursor, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
    OWNER_BRIEF_INBOX_TIME_BUDGET_MS, OWNER_BRIEF_MENTION_SPACE_LIMIT,
    OWNER_BRIEF_MENTION_TIME_BUDGET_MS,
};
use tokio::time::Instant;

use super::super::{api, store, text};
use crate::state::HubState;

pub(in crate::mcp::tools) async fn owner_brief(
    state: &HubState,
    args: Result<OwnerBriefArgs, String>,
) -> Result<String, String> {
    let (inbox_cursor, mentions_cursor) = args?.into_cursors()?;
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

    let mut documents: Vec<DocumentMetadata> = Vec::with_capacity(spaces.spaces.len() * 2);
    for space in &spaces.spaces {
        for slot in [
            DocumentSlot::SpaceMemory(space.id.clone()),
            DocumentSlot::SpaceBoard(space.id.clone()),
        ] {
            documents.push(store(
                state
                    .store
                    .get_document_metadata(slot.id(), super::super::scoped_coordinator()?)
                    .await,
            )?);
        }
    }
    let owner_mentions = scan_owner_mentions(state, &spaces.spaces, mentions_cursor).await?;

    let brief = build_owner_brief_projected(
        snapshot.generated_at_ms,
        &snapshot,
        &spaces.spaces,
        &documents,
        owner_mentions,
        pending_inbox,
    );
    text(&brief)
}

async fn scan_owner_mentions(
    state: &HubState,
    spaces: &[protocol::Space],
    cursor: Option<OwnerBriefMentionCursor>,
) -> Result<protocol::OwnerBriefMentionInput, String> {
    let mut space_ids: Vec<SpaceId> = spaces.iter().map(|space| space.id.clone()).collect();
    space_ids.sort_by(|left, right| left.as_str().cmp(right.as_str()));
    let (start_index, first_before) = mention_start(&space_ids, cursor.as_ref());
    let mut scan = OwnerBriefMentionScan::new();
    let started = Instant::now();
    let mut first_read = true;

    'spaces: for (spaces_scanned, (index, space_id)) in
        space_ids.iter().enumerate().skip(start_index).enumerate()
    {
        if spaces_scanned >= OWNER_BRIEF_MENTION_SPACE_LIMIT {
            scan.stop_with_cursor(space_id.clone(), None);
            break;
        }
        let mut before = if index == start_index {
            first_before.clone()
        } else {
            None
        };
        loop {
            if !scan.can_read_page()
                || (!first_read
                    && started.elapsed()
                        >= Duration::from_millis(OWNER_BRIEF_MENTION_TIME_BUDGET_MS))
            {
                scan.stop_with_cursor(space_id.clone(), before);
                break 'spaces;
            }
            first_read = false;
            let requested_before = before.as_ref().map(SpaceMessageCursor::encode);
            let page = store(
                state
                    .store
                    .space_message_list(
                        super::super::scoped_coordinator()?,
                        space_id.clone(),
                        MAX_SPACE_MESSAGE_LIMIT,
                        before.clone(),
                    )
                    .await,
            )?;
            let next = page.next_cursor;
            match scan.ingest_page(
                space_id,
                requested_before.as_deref(),
                page.messages,
                next.clone(),
            ) {
                OwnerBriefMentionPageStep::Continue => {
                    before = next.and_then(|value| SpaceMessageCursor::decode(&value));
                }
                OwnerBriefMentionPageStep::SpaceDone => break,
                OwnerBriefMentionPageStep::Truncated => break 'spaces,
            }
        }
        if scan.budget_exhausted() {
            if let Some(next_space) = space_ids.get(index + 1) {
                scan.stop_with_cursor(next_space.clone(), None);
            }
            break;
        }
    }
    Ok(scan.finish())
}

fn mention_start(
    spaces: &[SpaceId],
    cursor: Option<&OwnerBriefMentionCursor>,
) -> (usize, Option<SpaceMessageCursor>) {
    let Some(cursor) = cursor else {
        return (0, None);
    };
    match spaces.binary_search_by(|space| space.as_str().cmp(cursor.space_id.as_str())) {
        Ok(index) => (index, cursor.before.clone()),
        Err(index) => (index, None),
    }
}
