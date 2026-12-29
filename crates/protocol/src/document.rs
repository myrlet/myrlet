//! Coordinator-only Hub Memory, Space Board, and Space Memory documents
//! (`collaboration.md#coordinator-only-memory-and-space-board`).
//!
//! Three fixed Markdown slots exist: `hub:memory`, `space:<id>:board`, and
//! `space:<id>:memory`. Reads and writes are Admin or Owner-tier only; ordinary execution
//! Workers have no access and these documents never enter Task Context.

use serde::{Deserialize, Serialize};

use crate::id::{is_space_id, SpaceId, WorkerId};

/// Maximum UTF-8 size of one Document's Markdown.
pub const MAX_DOCUMENT_BYTES: usize = 64 * 1024;
/// Number of prior revisions retained per Document for rollback.
pub const MAX_DOCUMENT_REVISIONS: usize = 5;
/// Diagnostic used by every Document ID boundary.
pub const DOCUMENT_ID_RULE: &str = "a Document ID must be hub:memory, space:<space-id>:board, \
or space:<space-id>:memory";

/// One of the three fixed coordinator document slots.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DocumentSlot {
    HubMemory,
    SpaceBoard(SpaceId),
    SpaceMemory(SpaceId),
}

impl DocumentSlot {
    /// Parse and validate a canonical Document ID.
    pub fn parse(raw: &str) -> Option<Self> {
        if raw == "hub:memory" {
            return Some(Self::HubMemory);
        }
        let rest = raw.strip_prefix("space:")?;
        let (space_id, memory) = if let Some(id) = rest.strip_suffix(":board") {
            (id, false)
        } else {
            (rest.strip_suffix(":memory")?, true)
        };
        if !is_space_id(space_id) {
            return None;
        }
        let space_id = SpaceId::new(space_id);
        Some(if memory {
            Self::SpaceMemory(space_id)
        } else {
            Self::SpaceBoard(space_id)
        })
    }

    /// The deterministic Document ID.
    pub fn id(&self) -> String {
        match self {
            Self::HubMemory => "hub:memory".to_string(),
            Self::SpaceBoard(space_id) => format!("space:{space_id}:board"),
            Self::SpaceMemory(space_id) => format!("space:{space_id}:memory"),
        }
    }

    /// The referenced Space, or `None` for Hub-wide `hub:memory`.
    pub fn space_id(&self) -> Option<&SpaceId> {
        match self {
            Self::HubMemory => None,
            Self::SpaceBoard(space_id) | Self::SpaceMemory(space_id) => Some(space_id),
        }
    }
}

/// The authenticated principal that last wrote a Document or revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum DocumentAuthor {
    Admin,
    Worker { worker_id: WorkerId },
}

/// One Document slot with its current Markdown and revision fact.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Document {
    pub id: String,
    pub space_id: Option<SpaceId>,
    pub markdown: String,
    /// `0` until the slot is first written, then advances by one per accepted write.
    pub revision: u64,
    /// Absent for an unwritten slot (`revision: 0`).
    pub updated_by: Option<DocumentAuthor>,
    /// Absent for an unwritten slot (`revision: 0`).
    pub updated_at_ms: Option<i64>,
}

/// One Document slot's revision metadata without its Markdown body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentMetadata {
    pub id: String,
    pub space_id: Option<SpaceId>,
    /// `0` until the slot is first written, then advances by one per accepted write.
    pub revision: u64,
    /// Absent for an unwritten slot (`revision: 0`).
    pub updated_by: Option<DocumentAuthor>,
    /// Absent for an unwritten slot (`revision: 0`).
    pub updated_at_ms: Option<i64>,
}

impl From<&Document> for DocumentMetadata {
    fn from(document: &Document) -> Self {
        Self {
            id: document.id.clone(),
            space_id: document.space_id.clone(),
            revision: document.revision,
            updated_by: document.updated_by.clone(),
            updated_at_ms: document.updated_at_ms,
        }
    }
}

/// `PUT /v1/documents/{id}` request: replace Markdown under optimistic locking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutDocumentRequest {
    pub markdown: String,
    pub expected_revision: u64,
}

impl PutDocumentRequest {
    /// Validate the Markdown byte bound.
    pub fn validate(&self) -> Result<(), DocumentValidationError> {
        validate_document_markdown(&self.markdown)
    }
}

/// One retained prior Document revision.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRevision {
    pub revision: u64,
    pub markdown: String,
    pub updated_by: DocumentAuthor,
    pub saved_at_ms: i64,
}

/// `GET /v1/documents/{id}/revisions` response: retained prior revisions, newest first.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DocumentRevisionListResponse {
    pub revisions: Vec<DocumentRevision>,
}

/// Validate Document Markdown: bounded UTF-8; empty Markdown is allowed to clear a slot.
pub fn validate_document_markdown(text: &str) -> Result<(), DocumentValidationError> {
    if text.len() > MAX_DOCUMENT_BYTES {
        return Err(DocumentValidationError::TooLarge {
            size: text.len(),
            limit: MAX_DOCUMENT_BYTES,
        });
    }
    Ok(())
}

/// Rejection reasons for invalid Document Markdown.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum DocumentValidationError {
    #[error("document markdown is {size} bytes, exceeding the {limit}-byte limit")]
    TooLarge { size: usize, limit: usize },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn document_slots_parse_and_round_trip() {
        assert_eq!(
            DocumentSlot::parse("hub:memory"),
            Some(DocumentSlot::HubMemory)
        );
        let board = DocumentSlot::parse("space:myrlet:board").expect("board slot");
        assert_eq!(board.id(), "space:myrlet:board");
        assert_eq!(board.space_id(), Some(&SpaceId::new("myrlet")));
        let memory = DocumentSlot::parse("space:ops+prod:one:memory").expect("memory slot");
        assert_eq!(memory.id(), "space:ops+prod:one:memory");
        assert_eq!(memory.space_id(), Some(&SpaceId::new("ops+prod:one")));
    }

    #[test]
    fn invalid_document_ids_are_rejected() {
        for invalid in [
            "",
            "hub",
            "hub:board",
            "space:",
            "space::board",
            "space:ops",
            "space:ops:log",
            "space:..:board",
            "space:not valid:memory",
            "worker:0123456789AB0000:board",
            "doc:hub:memory",
        ] {
            assert!(DocumentSlot::parse(invalid).is_none(), "{invalid:?}");
        }
    }

    #[test]
    fn document_markdown_is_bounded_and_may_be_empty() {
        assert_eq!(validate_document_markdown(""), Ok(()));
        assert_eq!(
            validate_document_markdown(&"a".repeat(MAX_DOCUMENT_BYTES)),
            Ok(())
        );
        let too_large = "a".repeat(MAX_DOCUMENT_BYTES + 1);
        assert!(matches!(
            validate_document_markdown(&too_large),
            Err(DocumentValidationError::TooLarge { .. })
        ));
    }
}
