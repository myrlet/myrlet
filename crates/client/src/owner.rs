//! Cross-Space Owner brief composed from existing Hub read endpoints.

use protocol::{
    build_owner_brief, Document, DocumentSlot, InboxMessage, OwnerBrief, Space, SpaceMessage,
    MAX_INBOX_LIMIT, MAX_SPACE_MESSAGE_LIMIT,
};

use crate::error::ClientError;
use crate::ops::Client;

impl Client {
    /// One compact cross-Space operational snapshot for Owner Agents.
    ///
    /// Composes only existing authenticated read routes: the Global Snapshot, Space
    /// catalog, Coordinator Documents, bounded Space Chat pages, and Inbox pages. No new
    /// Hub route or persisted state is introduced.
    pub async fn owner_brief(&self) -> Result<OwnerBrief, ClientError> {
        let snapshot = self.snapshot().await?;
        let spaces: Vec<Space> = self.list_spaces().await?.spaces;

        let mut inbox_messages: Vec<InboxMessage> = Vec::new();
        let mut inbox_cursor: Option<String> = None;
        loop {
            let page = self
                .list_messages(Some(MAX_INBOX_LIMIT as u8), inbox_cursor.as_deref())
                .await?;
            inbox_messages.extend(page.messages);
            match page.next_cursor {
                Some(next) => inbox_cursor = Some(next),
                None => break,
            }
        }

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
            &inbox_messages,
        ))
    }
}
