//! Immutable claim snapshot DTOs and the metadata-only local index derived from them.

use serde::{Deserialize, Serialize};

use crate::id::WorkspaceId;

use super::local::{
    ContextIndex, ContextIndexPrompt, ContextIndexSkill, MAX_CONTEXT_INDEX_ENTRIES,
};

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::context::ContextSkillFile;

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
