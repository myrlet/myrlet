//! Cross-Space Owner brief composed from existing Hub read endpoints.

use std::time::{Duration, Instant};

use protocol::{
    build_owner_brief_projected, DocumentMetadata, DocumentSlot, OwnerBrief, OwnerBriefInboxScan,
    OwnerBriefInboxStep, OwnerBriefMentionCursor, OwnerBriefMentionPageStep, OwnerBriefMentionScan,
    Space, SpaceId, SpaceMessageCursor, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
    OWNER_BRIEF_INBOX_TIME_BUDGET_MS, OWNER_BRIEF_MENTION_SPACE_LIMIT,
    OWNER_BRIEF_MENTION_TIME_BUDGET_MS,
};

use crate::error::ClientError;
use crate::ops::Client;

impl Client {
    /// One compact cross-Space operational snapshot for Owner Agents.
    ///
    /// Composes only existing authenticated read routes: the Global Snapshot, Space
    /// catalog, Coordinator Documents, bounded Space Chat pages, and bounded Inbox pages.
    /// No new Hub route or persisted state is introduced. `inbox_cursor` resumes older
    /// Inbox scanning from a previous brief's `pendingInboxDecisionsNextCursor`.
    pub async fn owner_brief(&self, inbox_cursor: Option<&str>) -> Result<OwnerBrief, ClientError> {
        self.owner_brief_with_cursors(inbox_cursor, None).await
    }

    /// One compact brief with independent continuation cursors for Inbox and Space Chat scans.
    pub async fn owner_brief_with_cursors(
        &self,
        inbox_cursor: Option<&str>,
        mentions_cursor: Option<&str>,
    ) -> Result<OwnerBrief, ClientError> {
        let snapshot = self.snapshot().await?;
        let spaces: Vec<Space> = self.list_spaces().await?.spaces;

        let mut inbox = OwnerBriefInboxScan::new();
        let mut cursor = inbox_cursor.map(str::to_owned);
        let started = Instant::now();
        let mut first_page = true;
        loop {
            if !first_page
                && started.elapsed() >= Duration::from_millis(OWNER_BRIEF_INBOX_TIME_BUDGET_MS)
            {
                inbox.stop_with_cursor(cursor);
                break;
            }
            first_page = false;
            let page = self
                .list_messages(Some(MAX_INBOX_LIMIT as u8), cursor.as_deref())
                .await?;
            let next_cursor = page.next_cursor;
            match inbox.ingest_page(cursor.as_deref(), page.messages, next_cursor.clone()) {
                OwnerBriefInboxStep::Continue => {
                    let Some(next) = next_cursor else {
                        break;
                    };
                    cursor = Some(next);
                }
                OwnerBriefInboxStep::Done | OwnerBriefInboxStep::Truncated => break,
            }
        }
        let pending_inbox = inbox.finish();

        let mut documents: Vec<DocumentMetadata> = Vec::with_capacity(spaces.len() * 2);
        for space in &spaces {
            for slot in [
                DocumentSlot::SpaceMemory(space.id.clone()),
                DocumentSlot::SpaceBoard(space.id.clone()),
            ] {
                documents.push(self.get_document_metadata(&slot.id()).await?);
            }
        }
        let owner_mentions = self
            .scan_owner_mentions(&spaces, mentions_cursor.map(str::to_owned))
            .await?;

        Ok(build_owner_brief_projected(
            snapshot.generated_at_ms,
            &snapshot,
            &spaces,
            &documents,
            owner_mentions,
            pending_inbox,
        ))
    }

    async fn scan_owner_mentions(
        &self,
        spaces: &[Space],
        cursor: Option<String>,
    ) -> Result<protocol::OwnerBriefMentionInput, ClientError> {
        let cursor = match cursor.as_deref() {
            Some(raw) => Some(OwnerBriefMentionCursor::decode(raw).ok_or_else(|| {
                ClientError::InvalidArgument("invalid owner mention cursor".into())
            })?),
            None => None,
        };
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
                let page = self
                    .list_space_messages(
                        space_id,
                        Some(MAX_SPACE_MESSAGE_LIMIT as u8),
                        requested_before.as_deref(),
                    )
                    .await?;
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
