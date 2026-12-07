//! The three Prompt scopes, their deterministic IDs, and the management DTOs.

use serde::{Deserialize, Serialize};

use crate::id::{SpaceId, WorkerId};

/// The fixed name of the one Hub Prompt.
pub const HUB_PROMPT_NAME: &str = "myrlet";
/// Maximum UTF-8 size of one scoped Prompt.
pub const MAX_PROMPT_TEXT_BYTES: usize = 64 * 1024;

/// One Prompt scope. Its canonical ID is `hub`, `space:<spaceId>`, or `worker:<workerId>`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PromptScope {
    Hub,
    Space(SpaceId),
    Worker(WorkerId),
}

impl PromptScope {
    /// Parse and validate a canonical Prompt ID.
    pub fn parse(raw: &str) -> Option<Self> {
        if raw == "hub" {
            return Some(Self::Hub);
        }
        if let Some(id) = raw.strip_prefix("space:") {
            let id = SpaceId::new(id);
            return id.is_canonical().then_some(Self::Space(id));
        }
        if let Some(id) = raw.strip_prefix("worker:") {
            let id = WorkerId::new(id);
            return id.is_canonical().then_some(Self::Worker(id));
        }
        None
    }

    /// The deterministic Prompt ID.
    pub fn id(&self) -> String {
        match self {
            Self::Hub => "hub".to_string(),
            Self::Space(id) => format!("space:{id}"),
            Self::Worker(id) => format!("worker:{id}"),
        }
    }

    /// The Prompt name: `myrlet` for the Hub, otherwise the canonical resource ID.
    pub fn name(&self) -> String {
        match self {
            Self::Hub => HUB_PROMPT_NAME.to_string(),
            Self::Space(id) => id.to_string(),
            Self::Worker(id) => id.to_string(),
        }
    }

    /// Human scope label used in Context placeholders.
    pub fn label(&self) -> &'static str {
        match self {
            Self::Hub => "Hub",
            Self::Space(_) => "Space",
            Self::Worker(_) => "Worker",
        }
    }
}

/// One configured scoped Prompt with its full text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub id: String,
    pub name: String,
    pub text: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// One configured Prompt in a list: metadata only, never the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSummary {
    pub id: String,
    pub name: String,
    /// UTF-8 byte length of the current text.
    pub byte_length: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// `GET /v1/prompts` response: configured Prompts, id-ordered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptListResponse {
    pub prompts: Vec<PromptSummary>,
}

/// `PUT /v1/prompts/{id}` request: create or replace the scope's one Prompt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutPromptRequest {
    pub text: String,
}

/// `DELETE /v1/prompts/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeletePromptResponse {
    pub id: String,
    pub removed: bool,
}

/// Validate Prompt text: nonblank UTF-8 Markdown without NUL, within the fixed bound.
pub fn validate_prompt_text(text: &str) -> Result<(), PromptValidationError> {
    if text.trim().is_empty() {
        return Err(PromptValidationError::Empty);
    }
    if text.contains('\0') {
        return Err(PromptValidationError::Nul);
    }
    if text.len() > MAX_PROMPT_TEXT_BYTES {
        return Err(PromptValidationError::TooLarge {
            size: text.len(),
            limit: MAX_PROMPT_TEXT_BYTES,
        });
    }
    Ok(())
}

/// Rejection reasons for a Prompt ID or text.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PromptValidationError {
    #[error("a Prompt ID must be hub, space:<space-id>, or worker:<worker-id>")]
    InvalidId,
    #[error("prompt text must not be empty")]
    Empty,
    #[error("prompt text must not contain NUL")]
    Nul,
    #[error("prompt text is {size} bytes, exceeding the {limit}-byte limit")]
    TooLarge { size: usize, limit: usize },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompt_ids_are_deterministic_and_scopes_are_independent() {
        assert_eq!(PromptScope::parse("hub"), Some(PromptScope::Hub));
        assert_eq!(PromptScope::Hub.name(), "myrlet");
        let space = PromptScope::parse("space:myrlet").expect("space scope");
        assert_eq!(space.id(), "space:myrlet");
        assert_eq!(space.name(), "myrlet");
        let worker = PromptScope::parse("worker:wkr_0123456789AB").expect("worker scope");
        assert_eq!(worker.id(), "worker:wkr_0123456789AB");
        assert_ne!(space.id(), PromptScope::Hub.id());
        for invalid in [
            "",
            "hub:x",
            "space:",
            "space:..",
            "worker:mac-mini",
            "workspace:x",
            "prompt:hub",
        ] {
            assert!(PromptScope::parse(invalid).is_none(), "{invalid:?}");
        }
    }

    #[test]
    fn prompt_text_is_bounded_and_nonblank() {
        assert_eq!(validate_prompt_text("# Hub\n"), Ok(()));
        assert_eq!(
            validate_prompt_text(" \n"),
            Err(PromptValidationError::Empty)
        );
        assert_eq!(validate_prompt_text("a\0"), Err(PromptValidationError::Nul));
        let large = "a".repeat(MAX_PROMPT_TEXT_BYTES + 1);
        assert!(matches!(
            validate_prompt_text(&large),
            Err(PromptValidationError::TooLarge { .. })
        ));
    }
}
