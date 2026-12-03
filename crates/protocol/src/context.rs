//! Hub-managed prompt and skill catalogs, scope bindings, and the claim snapshot.
//!
//! Prompts and skills are separate namespaces. A binding names catalog entries in order;
//! the first claim resolves the Hub, Workspace, and claiming Worker scopes into one
//! immutable snapshot (`docs/design/hub-managed-context.md`).

use serde::{Deserialize, Serialize};
use std::collections::HashSet;

use crate::id::{is_workspace_id, TaskId, WorkerId, WorkspaceId};

/// Maximum length of a prompt or skill name (one URL/path segment).
pub const MAX_CONTEXT_NAME_CHARS: usize = 64;
/// Maximum serialized claim snapshot size.
pub const MAX_CONTEXT_SNAPSHOT_BYTES: usize = 1024 * 1024;
/// Maximum bytes of text returned by one paged local context read.
pub const MAX_CONTEXT_PAGE_BYTES: usize = 64 * 1024;
/// Maximum entries of each kind returned by the bounded local index.
pub const MAX_CONTEXT_INDEX_ENTRIES: usize = 512;

/// Whether `raw` is a safe prompt or skill name: one ASCII token, at most 64 characters.
pub fn is_context_name(raw: &str) -> bool {
    !raw.is_empty()
        && raw != "."
        && raw != ".."
        && raw.len() <= MAX_CONTEXT_NAME_CHARS
        && raw.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'+' | b'-')
        })
}

/// One named instruction text in the Hub catalog.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Prompt {
    pub name: String,
    pub text: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// `GET /v1/prompts` response: the current catalog, name-ordered.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PromptListResponse {
    pub prompts: Vec<Prompt>,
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

/// A binding scope. Its canonical wire/path token is `hub`, `workspace:<id>`, or
/// `worker:<id>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BindingScope {
    Hub,
    Workspace(WorkspaceId),
    Worker(WorkerId),
}

impl BindingScope {
    /// Parse and validate a canonical scope token.
    pub fn parse(raw: &str) -> Option<Self> {
        if raw == "hub" {
            return Some(Self::Hub);
        }
        if let Some(id) = raw.strip_prefix("workspace:") {
            let id = WorkspaceId::new(id);
            return id.is_canonical().then_some(Self::Workspace(id));
        }
        if let Some(id) = raw.strip_prefix("worker:") {
            let id = WorkerId::new(id);
            return id.is_canonical().then_some(Self::Worker(id));
        }
        None
    }

    /// Canonical scope token.
    pub fn as_str(&self) -> String {
        match self {
            Self::Hub => "hub".to_string(),
            Self::Workspace(id) => format!("workspace:{id}"),
            Self::Worker(id) => format!("worker:{id}"),
        }
    }
}

/// One scope's ordered prompt names and skill name set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Binding {
    pub scope: String,
    #[serde(default)]
    pub prompts: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
}

/// `PUT /v1/bindings/{scope}` request: replace both lists at one scope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetBindingsRequest {
    #[serde(default)]
    pub prompts: Vec<String>,
    #[serde(default)]
    pub skills: Vec<String>,
}

/// One effective prompt in a claim snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPrompt {
    pub name: String,
    /// Canonical binding scope that supplied this occurrence.
    pub source: String,
    pub text: String,
}

/// One file of an effective skill in a claim snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSkillFile {
    pub path: String,
    pub text: String,
}

/// One effective skill in a claim snapshot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextSkill {
    pub name: String,
    /// Every scope that bound this skill, in Hub, Workspace, Worker order.
    pub sources: Vec<String>,
    pub description: String,
    pub files: Vec<ContextSkillFile>,
}

/// The immutable context captured by the first committed claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaimContextSnapshot {
    pub workspace_id: WorkspaceId,
    pub prompts: Vec<ContextPrompt>,
    pub skills: Vec<ContextSkill>,
}

/// One prompt in the bounded local index: metadata only, never the body.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextIndexPrompt {
    pub name: String,
    pub source: String,
    pub byte_length: u64,
}

/// One skill in the bounded local index: metadata only, never file bodies.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextIndexSkill {
    pub name: String,
    pub sources: Vec<String>,
    pub description: String,
}

/// Bounded index returned by `myrlet context show`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextIndex {
    pub workspace_id: WorkspaceId,
    pub prompts: Vec<ContextIndexPrompt>,
    pub skills: Vec<ContextIndexSkill>,
    /// `true` when the fixed entry bound clipped either list.
    #[serde(default)]
    pub truncated: bool,
}

impl ClaimContextSnapshot {
    /// Build the metadata-only index, capped at the fixed per-list entry bound.
    pub fn index(&self) -> ContextIndex {
        let prompts = self
            .prompts
            .iter()
            .take(MAX_CONTEXT_INDEX_ENTRIES)
            .map(|prompt| ContextIndexPrompt {
                name: prompt.name.clone(),
                source: prompt.source.clone(),
                byte_length: prompt.text.len() as u64,
            })
            .collect();
        let skills = self
            .skills
            .iter()
            .take(MAX_CONTEXT_INDEX_ENTRIES)
            .map(|skill| ContextIndexSkill {
                name: skill.name.clone(),
                sources: skill.sources.clone(),
                description: skill.description.clone(),
            })
            .collect();
        let truncated = self.prompts.len() > MAX_CONTEXT_INDEX_ENTRIES
            || self.skills.len() > MAX_CONTEXT_INDEX_ENTRIES;
        ContextIndex {
            workspace_id: self.workspace_id.clone(),
            prompts,
            skills,
            truncated,
        }
    }

    /// UTF-8 text for `context prompts read` in effective order.
    pub fn prompts_text(&self, name: Option<&str>) -> Option<String> {
        if let Some(name) = name {
            let prompt = self.prompts.iter().find(|prompt| prompt.name == name)?;
            return Some(prompt.text.clone());
        }
        let mut text = String::new();
        for prompt in &self.prompts {
            text.push_str("# Prompt: ");
            text.push_str(&prompt.name);
            text.push_str(" (");
            text.push_str(&prompt.source);
            text.push_str(")\n\n");
            text.push_str(&prompt.text);
            if !prompt.text.ends_with('\n') {
                text.push('\n');
            }
            text.push('\n');
        }
        Some(text)
    }

    /// One requested skill file, `SKILL.md` by default.
    pub fn skill_text(&self, name: &str, path: Option<&str>) -> Option<String> {
        let skill = self.skills.iter().find(|skill| skill.name == name)?;
        let path = path.unwrap_or("SKILL.md");
        skill
            .files
            .iter()
            .find(|file| file.path == path)
            .map(|file| file.text.clone())
    }
}

/// One bounded local page. `nextCursor` is opaque to the caller; the final page has
/// `nextCursor: null` and `done: true`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPage {
    pub task_id: TaskId,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub text: String,
    pub done: bool,
    pub next_cursor: Option<String>,
}

/// Split `text` at a cursor into a UTF-8-boundary page no larger than
/// [`MAX_CONTEXT_PAGE_BYTES`].
pub fn page_text(
    text: &str,
    cursor: Option<&str>,
) -> Result<(String, bool, Option<String>), String> {
    let start = match cursor {
        Some(raw) => raw
            .parse::<usize>()
            .map_err(|_| "cursor is not a valid page offset".to_string())?,
        None => 0,
    };
    if start > text.len() || !text.is_char_boundary(start) {
        return Err("cursor is not a valid page boundary".to_string());
    }
    let mut end = (start + MAX_CONTEXT_PAGE_BYTES).min(text.len());
    while end > start && !text.is_char_boundary(end) {
        end -= 1;
    }
    let done = end >= text.len();
    let next = (!done).then(|| end.to_string());
    Ok((text[start..end].to_string(), done, next))
}

/// Validate the Hub-managed prompt write.
pub fn validate_prompt(name: &str, text: &str) -> Result<(), ContextValidationError> {
    validate_name(name)?;
    if text.trim().is_empty() {
        return Err(ContextValidationError::EmptyPrompt);
    }
    if text.contains('\0') {
        return Err(ContextValidationError::Nul);
    }
    if text.len() > MAX_CONTEXT_SNAPSHOT_BYTES {
        return Err(ContextValidationError::TooLarge);
    }
    Ok(())
}

/// Validate one skill replacement, including every relative path and the `SKILL.md` entry.
pub fn validate_skill(name: &str, request: &PutSkillRequest) -> Result<(), ContextValidationError> {
    validate_name(name)?;
    if request.files.is_empty() {
        return Err(ContextValidationError::EmptySkill);
    }
    let mut seen = HashSet::with_capacity(request.files.len());
    let mut has_entry = false;
    for file in &request.files {
        validate_skill_path(&file.path)?;
        if !seen.insert(file.path.as_str()) {
            return Err(ContextValidationError::DuplicateFilePath);
        }
        if file.text.contains('\0') {
            return Err(ContextValidationError::Nul);
        }
        if file.path == "SKILL.md" {
            has_entry = true;
        }
    }
    if !has_entry {
        return Err(ContextValidationError::MissingSkillEntry);
    }
    if let Some(description) = &request.description {
        if description.trim().is_empty() {
            return Err(ContextValidationError::EmptyDescription);
        }
        if description.len() > 1024 {
            return Err(ContextValidationError::DescriptionTooLong);
        }
    }
    Ok(())
}

/// Derive a short skill description from `SKILL.md` front matter or its first text line.
pub fn derive_skill_description(files: &[SkillFile]) -> String {
    let Some(entry) = files.iter().find(|file| file.path == "SKILL.md") else {
        return String::new();
    };
    let mut lines = entry.text.lines();
    if lines
        .clone()
        .next()
        .is_some_and(|line| line.trim() == "---")
    {
        let mut in_front = false;
        for line in lines.by_ref() {
            if line.trim() == "---" {
                if in_front {
                    break;
                }
                in_front = true;
                continue;
            }
            if in_front {
                if let Some(value) = line.strip_prefix("description:") {
                    let value = value.trim().trim_matches(['"', '\'']).trim();
                    if !value.is_empty() {
                        return truncate_description(value);
                    }
                }
            }
        }
    }
    for line in entry.text.lines() {
        let line = line.trim();
        if line.is_empty() || line == "---" || line.starts_with('#') || line.starts_with("name:") {
            continue;
        }
        if line.starts_with("description:") {
            let value = line.trim_start_matches("description:").trim();
            if !value.is_empty() {
                return truncate_description(value);
            }
        }
        return truncate_description(line);
    }
    String::new()
}

/// Validate one scope token and return its parsed form.
pub fn parse_binding_scope(raw: &str) -> Result<BindingScope, ContextValidationError> {
    BindingScope::parse(raw).ok_or(ContextValidationError::InvalidScope)
}

/// Reject duplicate names inside one binding list.
pub fn unique_binding_names(names: &[String]) -> Result<(), ContextValidationError> {
    let mut seen = HashSet::with_capacity(names.len());
    for name in names {
        validate_name(name)?;
        if !seen.insert(name.as_str()) {
            return Err(ContextValidationError::DuplicateBinding);
        }
    }
    Ok(())
}

fn validate_name(name: &str) -> Result<(), ContextValidationError> {
    if !is_context_name(name) {
        return Err(ContextValidationError::InvalidName);
    }
    Ok(())
}

fn validate_skill_path(path: &str) -> Result<(), ContextValidationError> {
    if path.is_empty()
        || path.starts_with('/')
        || path.contains('\0')
        || path.ends_with('/')
        || path
            .split('/')
            .any(|part| part.is_empty() || part == "." || part == "..")
    {
        return Err(ContextValidationError::InvalidSkillPath);
    }
    Ok(())
}

fn truncate_description(value: &str) -> String {
    let mut chars = value.chars();
    let mut out: String = chars.by_ref().take(240).collect();
    if chars.next().is_some() {
        out.push('…');
    }
    out
}

/// Rejection reasons for catalog and binding writes.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ContextValidationError {
    #[error("prompt and skill names must be ASCII tokens of at most 64 characters")]
    InvalidName,
    #[error("a binding scope must be hub, workspace:<id>, or worker:<id>")]
    InvalidScope,
    #[error("a binding list must not repeat a name")]
    DuplicateBinding,
    #[error("prompt text must not be empty")]
    EmptyPrompt,
    #[error("text must not contain NUL")]
    Nul,
    #[error("catalog content is too large")]
    TooLarge,
    #[error("a skill directory must contain at least SKILL.md")]
    EmptySkill,
    #[error("a skill directory must contain SKILL.md")]
    MissingSkillEntry,
    #[error("skill file paths must be safe relative paths")]
    InvalidSkillPath,
    #[error("skill file paths must be unique")]
    DuplicateFilePath,
    #[error("skill description must not be empty")]
    EmptyDescription,
    #[error("skill description is too long")]
    DescriptionTooLong,
}

/// Validate a binding scope against a concrete Workspace/Worker existence check.
pub fn is_workspace_scope_id(raw: &str) -> Option<WorkspaceId> {
    parse_binding_scope(raw).ok().and_then(|scope| match scope {
        BindingScope::Workspace(id) if is_workspace_id(id.as_str()) => Some(id),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files() -> Vec<SkillFile> {
        vec![
            SkillFile {
                path: "SKILL.md".into(),
                text: "---\nname: review\ndescription: Review safely.\n---\n\n# Review\n".into(),
            },
            SkillFile {
                path: "references/checklist.md".into(),
                text: "- one\n".into(),
            },
        ]
    }

    #[test]
    fn scope_tokens_are_canonical() {
        assert_eq!(
            BindingScope::parse("hub").map(|scope| scope.as_str()),
            Some("hub".into())
        );
        assert_eq!(
            BindingScope::parse("workspace:release-1").map(|scope| scope.as_str()),
            Some("workspace:release-1".into())
        );
        assert!(BindingScope::parse("workspace:..").is_none());
        assert!(BindingScope::parse("worker:not-a-worker").is_none());
    }

    #[test]
    fn skill_validation_requires_entry_and_safe_paths() {
        let request = PutSkillRequest {
            files: files(),
            description: None,
        };
        assert_eq!(validate_skill("review", &request), Ok(()));
        assert_eq!(derive_skill_description(&request.files), "Review safely.");
        let mut traversal = request.clone();
        traversal.files[1].path = "../escape".into();
        assert_eq!(
            validate_skill("review", &traversal),
            Err(ContextValidationError::InvalidSkillPath)
        );
        let mut missing = request;
        missing.files.retain(|file| file.path != "SKILL.md");
        assert_eq!(
            validate_skill("review", &missing),
            Err(ContextValidationError::MissingSkillEntry)
        );
    }

    #[test]
    fn pages_end_on_utf8_boundaries_and_report_the_final_page() {
        let text = "a".repeat(MAX_CONTEXT_PAGE_BYTES - 1) + "é";
        let (page, done, cursor) = page_text(&text, None).unwrap();
        assert!(!done);
        assert!(page.is_char_boundary(page.len()));
        let (tail, done, cursor2) = page_text(&text, cursor.as_deref()).unwrap();
        assert!(done);
        assert_eq!(cursor2, None);
        assert_eq!(format!("{page}{tail}"), text);
    }

    #[test]
    fn snapshot_index_omits_bodies_and_supports_named_reads() {
        let snapshot = ClaimContextSnapshot {
            workspace_id: WorkspaceId::new("general"),
            prompts: vec![ContextPrompt {
                name: "review".into(),
                source: "hub".into(),
                text: "Review.".into(),
            }],
            skills: vec![ContextSkill {
                name: "review".into(),
                sources: vec!["hub".into()],
                description: "Review safely.".into(),
                files: vec![ContextSkillFile {
                    path: "SKILL.md".into(),
                    text: "body".into(),
                }],
            }],
        };
        let index = snapshot.index();
        assert_eq!(index.prompts[0].byte_length, 7);
        assert_eq!(index.skills[0].sources, vec!["hub"]);
        assert_eq!(
            snapshot.prompts_text(Some("review")).as_deref(),
            Some("Review.")
        );
        assert_eq!(snapshot.skill_text("review", None).as_deref(), Some("body"));
    }
}
