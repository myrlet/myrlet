//! Admin-managed Hub capability list (`authorization.md#capability-list`).
//!
//! A capability names an environment constraint a Harness cannot remove by itself. The
//! Hub keeps one row per name; Workers report names in their inventory and Tasks require
//! names. Every change emits one `capability.changed` event.

use serde::{Deserialize, Serialize};

use crate::inventory::is_capability_name;

/// Maximum accepted capability description length in characters.
pub const MAX_CAPABILITY_DESCRIPTION_CHARS: usize = 256;

/// One Admin-listed capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Capability {
    pub name: String,
    pub description: String,
    pub created_at_ms: i64,
}

/// `GET /v1/capabilities` response: the whole list, name-ordered by the Hub.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityListResponse {
    pub capabilities: Vec<Capability>,
}

/// `POST /v1/capabilities` request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CreateCapabilityRequest {
    pub name: String,
    pub description: String,
}

impl CreateCapabilityRequest {
    /// Validate the capability name format and the description bound.
    pub fn validate(&self) -> Result<(), CapabilityValidationError> {
        if !is_capability_name(&self.name) {
            return Err(CapabilityValidationError::InvalidName);
        }
        if self.description.chars().count() > MAX_CAPABILITY_DESCRIPTION_CHARS {
            return Err(CapabilityValidationError::DescriptionTooLong);
        }
        if self.description.trim().is_empty() {
            return Err(CapabilityValidationError::EmptyDescription);
        }
        Ok(())
    }
}

/// `POST /v1/capabilities` response: the created capability.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateCapabilityResponse {
    pub capability: Capability,
}

/// `DELETE /v1/capabilities/{name}` response: the removed name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoveCapabilityResponse {
    pub name: String,
    pub removed: bool,
}

/// `capability.changed` event payload; written on every add and remove.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CapabilityChangedPayload {
    pub name: String,
    pub removed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum CapabilityValidationError {
    #[error("capability name must match `[a-z0-9][a-z0-9-]*` (at most 32 characters)")]
    InvalidName,
    #[error("capability description must not be empty")]
    EmptyDescription,
    #[error("capability description exceeds the maximum length")]
    DescriptionTooLong,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capability_round_trips_camel_case() {
        let capability = Capability {
            name: "docker".into(),
            description: "the Worker can run containers".into(),
            created_at_ms: 1_764_070_000_000,
        };
        let value = serde_json::to_value(&capability).unwrap();
        assert_eq!(value["name"], "docker");
        assert_eq!(value["createdAtMs"], 1_764_070_000_000_i64);
        assert_eq!(
            serde_json::from_value::<Capability>(value).unwrap(),
            capability
        );
        let list = CapabilityListResponse {
            capabilities: vec![capability],
        };
        assert_eq!(
            serde_json::to_value(&list).unwrap()["capabilities"][0]["name"],
            "docker"
        );
    }

    #[test]
    fn create_request_validates_name_format_and_description_bounds() {
        let request: CreateCapabilityRequest =
            serde_json::from_str(r#"{"name":"homelab-net","description":"reachable"}"#).unwrap();
        assert_eq!(request.validate(), Ok(()));
        for bad in ["Docker", "a_b", "-x", ""] {
            let invalid = CreateCapabilityRequest {
                name: bad.into(),
                description: "d".into(),
            };
            assert_eq!(
                invalid.validate(),
                Err(CapabilityValidationError::InvalidName),
                "{bad:?} must be rejected"
            );
        }
        let blank = CreateCapabilityRequest {
            name: "docker".into(),
            description: "  ".into(),
        };
        assert_eq!(
            blank.validate(),
            Err(CapabilityValidationError::EmptyDescription)
        );
        let long = CreateCapabilityRequest {
            name: "docker".into(),
            description: "d".repeat(MAX_CAPABILITY_DESCRIPTION_CHARS + 1),
        };
        assert_eq!(
            long.validate(),
            Err(CapabilityValidationError::DescriptionTooLong)
        );
        assert!(serde_json::from_str::<CreateCapabilityRequest>(
            r#"{"name":"docker","description":"d","extra":1}"#
        )
        .is_err());
    }

    #[test]
    fn changed_payload_and_remove_response_use_the_camel_case_shape() {
        let payload = CapabilityChangedPayload {
            name: "docker".into(),
            removed: true,
        };
        assert_eq!(
            serde_json::to_value(&payload).unwrap(),
            serde_json::json!({ "name": "docker", "removed": true })
        );
        let response = RemoveCapabilityResponse {
            name: "xcode".into(),
            removed: true,
        };
        assert_eq!(
            serde_json::to_value(&response).unwrap(),
            serde_json::json!({ "name": "xcode", "removed": true })
        );
        let created = CreateCapabilityResponse {
            capability: Capability {
                name: "xcode".into(),
                description: "macOS Xcode tooling".into(),
                created_at_ms: 1,
            },
        };
        assert_eq!(
            serde_json::to_value(&created).unwrap()["capability"]["name"],
            "xcode"
        );
    }
}
