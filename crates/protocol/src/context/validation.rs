//! Shared context-name, skill-path, scope, and catalog-content validation.

use std::collections::HashSet;

use super::catalog::{PutSkillRequest, SkillFile};

/// Maximum length of a prompt or skill name (one URL/path segment).
pub const MAX_CONTEXT_NAME_CHARS: usize = 64;
/// Maximum serialized claim snapshot size.
pub const MAX_CONTEXT_SNAPSHOT_BYTES: usize = 1024 * 1024;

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

pub(super) fn validate_name(name: &str) -> Result<(), ContextValidationError> {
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
}
