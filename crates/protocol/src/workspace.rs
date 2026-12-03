//! Logical Workspaces: a stable Task grouping and display name.
//!
//! A Workspace is a logical Task context only. It is not a filesystem workspace,
//! worktree, Harness Session, sandbox, or security boundary (`workspaces.md`). Reusable
//! prompt content lives only in the Hub-managed prompt catalog and its bindings.

use serde::{Deserialize, Serialize};

use crate::id::WorkspaceId;

/// Maximum display-name length in characters.
pub const MAX_WORKSPACE_NAME_CHARS: usize = 128;

/// One persistent logical Workspace.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Workspace {
    pub id: WorkspaceId,
    pub name: String,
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
}

impl CreateWorkspaceRequest {
    /// Validate the stable identifier and display name.
    pub fn validate(&self) -> Result<(), WorkspaceValidationError> {
        if !self.id.is_canonical() {
            return Err(WorkspaceValidationError::InvalidId);
        }
        validate_name(&self.name)
    }
}

/// `PATCH /v1/workspaces/{id}` request.
///
/// An absent field is left unchanged; the identifier itself is immutable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateWorkspaceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl UpdateWorkspaceRequest {
    /// Validate every present field; an absent field is not checked.
    pub fn validate(&self) -> Result<(), WorkspaceValidationError> {
        if let Some(name) = &self.name {
            validate_name(name)?;
        }
        if self.name.is_none() {
            return Err(WorkspaceValidationError::EmptyUpdate);
        }
        Ok(())
    }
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
    #[error("workspace update must change the name")]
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn workspace_round_trips_camel_case() {
        let workspace = Workspace {
            id: WorkspaceId::new("homelab"),
            name: "Homelab".into(),
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let value = serde_json::to_value(&workspace).unwrap();
        assert_eq!(value["id"], "homelab");
        assert_eq!(value["createdAtMs"], 1);
        assert!(value.get("prompt").is_none());
        assert_eq!(
            serde_json::from_value::<Workspace>(value).unwrap(),
            workspace
        );
    }

    #[test]
    fn create_validates_id_and_name() {
        let valid = CreateWorkspaceRequest {
            id: WorkspaceId::new("build.ops"),
            name: "Build Ops".into(),
        };
        assert_eq!(valid.validate(), Ok(()));
        let bad_id = CreateWorkspaceRequest {
            id: WorkspaceId::new("not valid"),
            name: "n".into(),
        };
        assert_eq!(bad_id.validate(), Err(WorkspaceValidationError::InvalidId));
        for id in [".", ".."] {
            let invalid = CreateWorkspaceRequest {
                id: WorkspaceId::new(id),
                name: "n".into(),
            };
            assert_eq!(invalid.validate(), Err(WorkspaceValidationError::InvalidId));
        }
        let blank = CreateWorkspaceRequest {
            id: WorkspaceId::new("x"),
            name: "  ".into(),
        };
        assert_eq!(blank.validate(), Err(WorkspaceValidationError::EmptyName));
    }

    #[test]
    fn update_requires_a_name_and_rejects_old_prompt_fields() {
        let update: UpdateWorkspaceRequest = serde_json::from_str(r#"{"name":"n"}"#).unwrap();
        assert_eq!(update.name.as_deref(), Some("n"));
        assert_eq!(
            UpdateWorkspaceRequest::default().validate(),
            Err(WorkspaceValidationError::EmptyUpdate)
        );
        assert!(serde_json::from_str::<UpdateWorkspaceRequest>(r#"{"prompt":null}"#).is_err());
        assert!(serde_json::from_str::<UpdateWorkspaceRequest>(r#"{"id":"other"}"#).is_err());
    }
}
