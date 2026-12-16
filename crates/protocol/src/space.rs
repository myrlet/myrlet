//! Logical Spaces: a stable Task grouping and display name.
//!
//! A Space is a logical Task grouping only. It is not a filesystem workspace,
//! worktree, Harness Session, sandbox, or security boundary (`spaces.md`). Its optional
//! Space Prompt is a scoped Prompt (`space:<id>`), not a Space field.

use serde::{Deserialize, Serialize};

use crate::id::{SpaceId, WorkerId};

/// Maximum display-name length in characters.
pub const MAX_SPACE_NAME_CHARS: usize = 128;

/// Ordered per-Space Worker access level (`spaces.md#worker-space-grants`).
///
/// `read` discovers and reads Tasks; `execute` also claims and runs queued Tasks;
/// `collaborate` also Appends to and Closes another live Task in the same Space.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpaceAccessLevel {
    Read,
    Execute,
    Collaborate,
}

impl SpaceAccessLevel {
    /// Whether this level includes `required` (levels are ordered).
    pub fn covers(self, required: Self) -> bool {
        self >= required
    }
}

wire_tokens! {
    SpaceAccessLevel {
        Read => "read",
        Execute => "execute",
        Collaborate => "collaborate",
    }
}

/// One explicit per-Space Worker grant.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceGrant {
    pub space_id: SpaceId,
    pub worker_id: WorkerId,
    pub level: SpaceAccessLevel,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// `GET /v1/spaces/{id}/grants` response: explicit grants, Worker-ID ordered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceGrantListResponse {
    pub space_id: SpaceId,
    pub grants: Vec<SpaceGrant>,
}

/// `PUT /v1/spaces/{id}/grants/{workerId}` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutSpaceGrantRequest {
    pub level: SpaceAccessLevel,
}

/// `DELETE /v1/spaces/{id}/grants/{workerId}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSpaceGrantResponse {
    pub space_id: SpaceId,
    pub worker_id: WorkerId,
    pub removed: bool,
}

/// One persistent logical Space.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Space {
    pub id: SpaceId,
    pub name: String,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// `GET /v1/spaces` response: the whole catalog, id-ordered by the Hub.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceListResponse {
    pub spaces: Vec<Space>,
}

/// `POST /v1/spaces` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateSpaceRequest {
    pub id: SpaceId,
    pub name: String,
}

impl CreateSpaceRequest {
    /// Validate the stable identifier and display name.
    pub fn validate(&self) -> Result<(), SpaceValidationError> {
        if !self.id.is_canonical() {
            return Err(SpaceValidationError::InvalidId);
        }
        validate_name(&self.name)
    }
}

/// `PATCH /v1/spaces/{id}` request.
///
/// An absent field is left unchanged; the identifier itself is immutable.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UpdateSpaceRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

impl UpdateSpaceRequest {
    /// Validate every present field; an absent field is not checked.
    pub fn validate(&self) -> Result<(), SpaceValidationError> {
        if let Some(name) = &self.name {
            validate_name(name)?;
        }
        if self.name.is_none() {
            return Err(SpaceValidationError::EmptyUpdate);
        }
        Ok(())
    }
}

/// `DELETE /v1/spaces/{id}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteSpaceResponse {
    pub id: SpaceId,
    pub removed: bool,
}

/// `space.changed` event payload; written on every create, update, and delete.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpaceChangedPayload {
    pub id: SpaceId,
    pub removed: bool,
}

/// Rejection reasons for an invalid Space request.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum SpaceValidationError {
    #[error("space id must match the ASCII token format (at most 64 characters)")]
    InvalidId,
    #[error("space name must not be empty")]
    EmptyName,
    #[error("space name exceeds the maximum length")]
    NameTooLong,
    #[error("space update must change the name")]
    EmptyUpdate,
}

fn validate_name(name: &str) -> Result<(), SpaceValidationError> {
    if name.trim().is_empty() {
        return Err(SpaceValidationError::EmptyName);
    }
    if name.chars().count() > MAX_SPACE_NAME_CHARS {
        return Err(SpaceValidationError::NameTooLong);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_round_trips_camel_case() {
        let space = Space {
            id: SpaceId::new("homelab"),
            name: "Homelab".into(),
            created_at_ms: 1,
            updated_at_ms: 2,
        };
        let value = serde_json::to_value(&space).unwrap();
        assert_eq!(value["id"], "homelab");
        assert_eq!(value["createdAtMs"], 1);
        assert!(value.get("prompt").is_none());
        assert_eq!(serde_json::from_value::<Space>(value).unwrap(), space);
    }

    #[test]
    fn create_validates_id_and_name() {
        let valid = CreateSpaceRequest {
            id: SpaceId::new("build.ops"),
            name: "Build Ops".into(),
        };
        assert_eq!(valid.validate(), Ok(()));
        let bad_id = CreateSpaceRequest {
            id: SpaceId::new("not valid"),
            name: "n".into(),
        };
        assert_eq!(bad_id.validate(), Err(SpaceValidationError::InvalidId));
        for id in [".", ".."] {
            let invalid = CreateSpaceRequest {
                id: SpaceId::new(id),
                name: "n".into(),
            };
            assert_eq!(invalid.validate(), Err(SpaceValidationError::InvalidId));
        }
        let blank = CreateSpaceRequest {
            id: SpaceId::new("x"),
            name: "  ".into(),
        };
        assert_eq!(blank.validate(), Err(SpaceValidationError::EmptyName));
    }

    #[test]
    fn update_requires_a_name_and_rejects_old_prompt_fields() {
        let update: UpdateSpaceRequest = serde_json::from_str(r#"{"name":"n"}"#).unwrap();
        assert_eq!(update.name.as_deref(), Some("n"));
        assert_eq!(
            UpdateSpaceRequest::default().validate(),
            Err(SpaceValidationError::EmptyUpdate)
        );
        assert!(serde_json::from_str::<UpdateSpaceRequest>(r#"{"prompt":null}"#).is_err());
        assert!(serde_json::from_str::<UpdateSpaceRequest>(r#"{"id":"other"}"#).is_err());
    }
}
