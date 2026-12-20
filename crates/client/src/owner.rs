//! Cross-Space Owner brief composed from existing Hub read endpoints.

use std::time::{Duration, Instant};

use protocol::{
    build_owner_brief, Document, DocumentSlot, OwnerBrief, OwnerBriefInboxScan,
    OwnerBriefInboxStep, Space, SpaceMessage, MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
    OWNER_BRIEF_INBOX_TIME_BUDGET_MS,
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

        let mut documents: Vec<Document> = Vec::with_capacity(spaces.len() * 2);
        let mut space_messages: Vec<SpaceMessage> = Vec::new();
        for space in &spaces {
            for slot in [
                DocumentSlot::SpaceMemory(space.id.clone()),
                DocumentSlot::SpaceBoard(space.id.clone()),
            ] {
                documents.push(self.get_document(&slot.id()).await?);
            }
            let page = self
                .list_space_messages(&space.id, Some(MAX_SPACE_MESSAGE_LIMIT as u8), None)
                .await?;
            space_messages.extend(page.messages);
        }

        Ok(build_owner_brief(
            snapshot.generated_at_ms,
            &snapshot,
            &spaces,
            &documents,
            &space_messages,
            pending_inbox,
        ))
    }
}
