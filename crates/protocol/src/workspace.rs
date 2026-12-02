//! Logical Workspaces: a stable Task grouping with a reusable execution prompt.
//!
//! A Workspace is a logical Task context only. It is not a filesystem workspace,
//! worktree, Harness Session, sandbox, or security boundary (`workspaces.md`).

use serde::{Deserialize, Serialize};

use crate::id::WorkspaceId;

/// Maximum display-name length in characters.
pub const MAX_WORKSPACE_NAME_CHARS: usize = 128;

/// Maximum Workspace prompt size in UTF-8 bytes.
pub const MAX_WORKSPACE_PROMPT_BYTES: usize = 64 * 1024;

/// Maximum Worker-level prompt size in UTF-8 bytes.
pub const MAX_WORKER_PROMPT_BYTES: usize = 64 * 1024;

/// One persistent logical Workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
    /// Optional reusable context delivered in the startup prompt of claimed Tasks.
    pub prompt: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// `GET /v1/workspaces` response: the whole catalog, id-ordered by the Hub.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceListResponse {
    pub workspaces: Vec<Workspace>,
}

/// `POST /v1/workspaces` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateWorkspaceRequest {
    pub id: WorkspaceId,
    pub name: String,
    #[serde(default)]
    pub prompt: Option<String>,
}

impl CreateWorkspaceRequest {
    /// Validate the stable identifier, display name, and prompt bound.
    pub fn validate(&self) -> Result<(), WorkspaceValidationError> {
        if !self.id.is_canonical() {
            return Err(WorkspaceValidationError::InvalidId);
        }
        validate_name(&self.name)?;
        validate_prompt(self.prompt.as_deref())
    }
}

/// `PATCH /v1/workspaces/{id}` request.
///
/// An absent field is left unchanged; an explicit `null` prompt clears it. The
/// identifier itself is immutable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateWorkspaceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub prompt: Option<Option<String>>,
}

impl UpdateWorkspaceRequest {
    /// Validate every present field; an absent field is not checked.
    pub fn validate(&self) -> Result<(), WorkspaceValidationError> {
        if let Some(name) = &self.name {
            validate_name(name)?;
        }
        if let Some(prompt) = &self.prompt {
            validate_prompt(prompt.as_deref())?;
        }
        if self.name.is_none() && self.prompt.is_none() {
            return Err(WorkspaceValidationError::EmptyUpdate);
        }
        Ok(())
    }
}

/// A present field (even `null`) deserializes to `Some(..)`, so an explicit `null` clears.
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

/// `DELETE /v1/workspaces/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteWorkspaceResponse {
    pub id: WorkspaceId,
    pub removed: bool,
}

/// `workspace.changed` event payload; written on every create, update, and delete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceChangedPayload {
    pub id: WorkspaceId,
    pub removed: bool,
}

/// Rejection reasons for an invalid Workspace request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorkspaceValidationError {
    #[error("workspace id must match the ASCII token format (at most 64 characters)")]
    InvalidId,
    #[error("workspace name must not be empty")]
    EmptyName,
    #[error("workspace name exceeds the maximum length")]
    NameTooLong,
    #[error("workspace prompt must not be empty")]
    EmptyPrompt,
    #[error("workspace prompt must not contain NUL")]
    PromptContainsNul,
    #[error("workspace prompt exceeds the maximum size")]
    PromptTooLong,
    #[error("workspace update must change the name or prompt")]
    EmptyUpdate,
}

fn validate_name(name: &str) -> Result<(), WorkspaceValidationError> {
    if name.trim().is_empty() {
        return Err(WorkspaceValidationError::EmptyName);
    }
    if name.chars().count() > MAX_WORKSPACE_NAME_CHARS {
        return Err(WorkspaceValidationError::NameTooLong);
    }
    Ok(())
}

fn validate_prompt(prompt: Option<&str>) -> Result<(), WorkspaceValidationError> {
    let Some(prompt) = prompt else {
        return Ok(());
    };
    if prompt.trim().is_empty() {
        return Err(WorkspaceValidationError::EmptyPrompt);
    }
    if prompt.contains('\0') {
        return Err(WorkspaceValidationError::PromptContainsNul);
    }
    if prompt.len() > MAX_WORKSPACE_PROMPT_BYTES {
        return Err(WorkspaceValidationError::PromptTooLong);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_round_trips_camel_case() {
        let workspace = Workspace {
            id: WorkspaceId::new("homelab"),
            name: "Homelab".into(),
            prompt: Some("Use the homelab conventions.".into()),
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let value = serde_json::to_value(&workspace).unwrap();
        assert_eq!(value["id"], "homelab");
        assert_eq!(value["prompt"], "Use the homelab conventions.");
        assert_eq!(value["createdAtMs"], 1);
        assert_eq!(
            serde_json::from_value::<Workspace>(value).unwrap(),
            workspace
        );
    }

    #[test]
    fn create_validates_id_name_and_prompt_bounds() {
        let valid = CreateWorkspaceRequest {
            id: WorkspaceId::new("build.ops"),
            name: "Build Ops".into(),
            prompt: Some("p".into()),
        };
        assert_eq!(valid.validate(), Ok(()));
        let bad_id = CreateWorkspaceRequest {
            id: WorkspaceId::new("not valid"),
            name: "n".into(),
            prompt: None,
        };
        assert_eq!(bad_id.validate(), Err(WorkspaceValidationError::InvalidId));
        // `.` and `..` cannot round-trip as a single URL path segment.
        for id in [".", ".."] {
            let invalid = CreateWorkspaceRequest {
                id: WorkspaceId::new(id),
                name: "n".into(),
                prompt: None,
            };
            assert_eq!(invalid.validate(), Err(WorkspaceValidationError::InvalidId));
        }
        let long_prompt = CreateWorkspaceRequest {
            id: WorkspaceId::new("x"),
            name: "n".into(),
            prompt: Some("p".repeat(MAX_WORKSPACE_PROMPT_BYTES + 1)),
        };
        assert_eq!(
            long_prompt.validate(),
            Err(WorkspaceValidationError::PromptTooLong)
        );
        let blank = CreateWorkspaceRequest {
            id: WorkspaceId::new("x"),
            name: "n".into(),
            prompt: Some("  ".into()),
        };
        assert_eq!(blank.validate(), Err(WorkspaceValidationError::EmptyPrompt));
        let nul = CreateWorkspaceRequest {
            id: WorkspaceId::new("x"),
            name: "n".into(),
            prompt: Some("before\0after".into()),
        };
        assert_eq!(
            nul.validate(),
            Err(WorkspaceValidationError::PromptContainsNul)
        );
    }

    #[test]
    fn update_distinguishes_absent_from_clearing_prompt() {
        let absent: UpdateWorkspaceRequest = serde_json::from_str(r#"{"name":"n"}"#).unwrap();
        assert_eq!(absent.prompt, None);
        let cleared: UpdateWorkspaceRequest = serde_json::from_str(r#"{"prompt":null}"#).unwrap();
        assert_eq!(cleared.prompt, Some(None));
        let set: UpdateWorkspaceRequest = serde_json::from_str(r#"{"prompt":"context"}"#).unwrap();
        assert_eq!(set.prompt, Some(Some("context".into())));
        assert_eq!(
            UpdateWorkspaceRequest::default().validate(),
            Err(WorkspaceValidationError::EmptyUpdate)
        );
        assert!(serde_json::from_str::<UpdateWorkspaceRequest>(r#"{"id":"other"}"#).is_err());
    }
}
