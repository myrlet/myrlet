//! Canonical prompt and skill catalog DTOs.

use serde::{Deserialize, Serialize};

/// One named instruction text in the Hub catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub name: String,
    pub text: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// One prompt in a catalog list: metadata only, never the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptSummary {
    pub name: String,
    /// UTF-8 byte length of the current prompt text.
    pub byte_length: u64,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// `GET /v1/prompts` response: the current catalog, name-ordered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptListResponse {
    pub prompts: Vec<PromptSummary>,
}

/// `PUT /v1/prompts/{name}` request: replace the current prompt text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutPromptRequest {
    pub text: String,
}

/// One complete file in a skill directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SkillFile {
    pub path: String,
    pub text: String,
}

/// `PUT /v1/skills/{name}` request: replace the skill directory atomically.
///
/// `description` is optional; when absent it is derived from `SKILL.md`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutSkillRequest {
    pub files: Vec<SkillFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

/// One complete skill entry, including every bound file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub files: Vec<SkillFile>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// File metadata in a skill list without its content.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillFileSummary {
    pub path: String,
    pub size: u64,
}

/// Catalog listing entry for one skill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillSummary {
    pub name: String,
    pub description: String,
    pub files: Vec<SkillFileSummary>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// `GET /v1/skills` response: the current catalog, name-ordered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SkillListResponse {
    pub skills: Vec<SkillSummary>,
}
