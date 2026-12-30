use serde::Deserialize;

use super::{parse_space, validate_doc_id};
use crate::document::PutDocumentRequest;
use crate::id::SpaceId;
use crate::inbox::InboxCursor;
use crate::owner_brief::OwnerBriefMentionCursor;

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ShowDocArgs {
    pub doc_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct UpdateDocArgs {
    pub doc_id: String,
    pub markdown: String,
    pub expected_revision: u64,
}

impl UpdateDocArgs {
    pub fn into_request(self) -> Result<(String, PutDocumentRequest), String> {
        validate_doc_id(&self.doc_id)?;
        Ok((
            self.doc_id,
            PutDocumentRequest {
                markdown: self.markdown,
                expected_revision: self.expected_revision,
            },
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct WatchAttentionArgs {
    pub space_id: Option<String>,
    pub timeout_seconds: Option<u64>,
    pub continuation: Option<String>,
}

impl WatchAttentionArgs {
    pub fn into_parts(self) -> Result<(Option<SpaceId>, u64, Option<String>), String> {
        let space = self.space_id.as_deref().map(parse_space).transpose()?;
        let timeout = self.timeout_seconds.unwrap_or(300);
        if !(1..=86_400).contains(&timeout) {
            return Err(format!(
                "timeout_seconds must be between 1 and 86400, got {timeout}"
            ));
        }
        Ok((space, timeout, self.continuation))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct OwnerBriefArgs {
    pub inbox_cursor: Option<String>,
    pub mentions_cursor: Option<String>,
}

impl OwnerBriefArgs {
    /// Validate and decode the optional continuation cursor for older Inbox scanning.
    pub fn into_cursor(self) -> Result<Option<InboxCursor>, String> {
        self.into_cursors().map(|cursors| cursors.0)
    }

    /// Validate and decode both independent brief continuation cursors.
    pub fn into_cursors(
        self,
    ) -> Result<(Option<InboxCursor>, Option<OwnerBriefMentionCursor>), String> {
        let inbox = self
            .inbox_cursor
            .map(|raw| {
                InboxCursor::decode(&raw).ok_or_else(|| {
                    "inbox_cursor must be a valid Inbox cursor returned by a previous owner brief"
                        .to_owned()
                })
            })
            .transpose()?;
        let mentions = self
            .mentions_cursor
            .map(|raw| {
                OwnerBriefMentionCursor::decode(&raw).ok_or_else(|| {
                    "mentions_cursor must be a valid mention cursor returned by a previous owner brief"
                        .to_owned()
                })
            })
            .transpose()?;
        Ok((inbox, mentions))
    }
}
