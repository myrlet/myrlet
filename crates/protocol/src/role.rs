//! Static Role (Task Blueprint) DTOs and validation rules.
//!
//! A Role bundles submission defaults for one-command Task instantiation. It is a static
//! stored template, never a runtime controller or replica manager.

use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::str::FromStr;
use thiserror::Error;

use crate::id::SpaceId;
use crate::task::{TaskExecution, TaskPriority, TaskRouting};

/// Maximum length of a Role name in bytes.
pub const MAX_ROLE_NAME_CHARS: usize = 59;
/// Rule text shared by path, body, and CLI validation.
pub const ROLE_NAME_RULE: &str = "a Role name must be 1-59 lowercase ASCII letters, digits, '.', '_', or '-', starting with a letter or digit";

/// Validation failure for a Role name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
#[error("{ROLE_NAME_RULE}")]
pub struct InvalidRoleName;

/// Whether `raw` is a canonical Role name slug.
pub fn is_role_name(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    let Some(&first) = bytes.first() else {
        return false;
    };
    bytes.len() <= MAX_ROLE_NAME_CHARS
        && (first.is_ascii_lowercase() || first.is_ascii_digit())
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

/// A validated canonical Role name.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoleName(String);

impl RoleName {
    pub fn new(value: impl AsRef<str>) -> Result<Self, InvalidRoleName> {
        let value = value.as_ref();
        is_role_name(value)
            .then(|| Self(value.to_owned()))
            .ok_or(InvalidRoleName)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RoleName {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl AsRef<str> for RoleName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for RoleName {
    type Err = InvalidRoleName;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        Self::new(value)
    }
}

impl TryFrom<String> for RoleName {
    type Error = InvalidRoleName;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl Serialize for RoleName {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RoleName {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Self::new(raw).map_err(|error| serde::de::Error::custom(format!("invalid `name`: {error}")))
    }
}

/// One static Role blueprint definition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleDefinition {
    pub name: RoleName,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub prompt_key: Option<String>,
    #[serde(default)]
    pub space_id: Option<SpaceId>,
    /// Default claim priority a Task submitted from this Role inherits when it omits one.
    #[serde(default)]
    pub priority: TaskPriority,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub routing: TaskRouting,
    #[serde(default)]
    pub execution: TaskExecution,
}

impl RoleDefinition {
    /// Validate static Role fields. Prompt and Space existence are checked by the Store.
    pub fn validate(&self) -> Result<(), RoleValidationError> {
        if !is_role_name(self.name.as_str()) {
            return Err(RoleValidationError::InvalidName);
        }
        if let Some(key) = &self.prompt_key {
            if !crate::is_named_prompt_key(key) {
                return Err(RoleValidationError::InvalidPromptKey);
            }
        }
        crate::task::validate_tag_list(&self.tags)
            .map_err(|error| RoleValidationError::TaskDefinition(error.to_string()))?;
        let role_tag = format!("role:{}", self.name);
        let automatic = usize::from(!self.tags.contains(&role_tag));
        if self.tags.len() + automatic > crate::task::MAX_TAGS {
            return Err(RoleValidationError::TaskDefinition(
                crate::TaskValidationError::TooManyTags.to_string(),
            ));
        }
        if self.routing.required_capabilities.len() > crate::MAX_WORKER_CAPABILITIES {
            return Err(RoleValidationError::TaskDefinition(
                crate::TaskValidationError::TooManyRequiredCapabilities.to_string(),
            ));
        }
        if self
            .routing
            .required_capabilities
            .iter()
            .any(|name| !crate::is_capability_name(name))
        {
            return Err(RoleValidationError::TaskDefinition(
                crate::TaskValidationError::InvalidCapability.to_string(),
            ));
        }
        if let Some(name) = &self.routing.preferred_executor_name {
            if !crate::is_executor_name(name) {
                return Err(RoleValidationError::TaskDefinition(
                    crate::TaskValidationError::InvalidExecutorName.to_string(),
                ));
            }
        }
        if let Some(model) = &self.execution.preferred_model {
            if model.len() > crate::task::MAX_PREFERRED_MODEL_BYTES {
                return Err(RoleValidationError::TaskDefinition(
                    crate::TaskValidationError::PreferredModelTooLong.to_string(),
                ));
            }
        }
        if self
            .execution
            .timeout_seconds
            .is_some_and(|seconds| seconds > i64::MAX as u64 / 1_000)
        {
            return Err(RoleValidationError::TaskDefinition(
                crate::TaskValidationError::TimeoutTooLong.to_string(),
            ));
        }
        Ok(())
    }
}

/// A stored Role record including Hub-owned timestamps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleRecord {
    pub name: RoleName,
    pub description: String,
    pub prompt_key: Option<String>,
    pub space_id: Option<SpaceId>,
    #[serde(default)]
    pub priority: TaskPriority,
    pub tags: Vec<String>,
    pub routing: TaskRouting,
    pub execution: TaskExecution,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl RoleRecord {
    pub fn definition(&self) -> RoleDefinition {
        RoleDefinition {
            name: self.name.clone(),
            description: self.description.clone(),
            prompt_key: self.prompt_key.clone(),
            space_id: self.space_id.clone(),
            priority: self.priority,
            tags: self.tags.clone(),
            routing: self.routing.clone(),
            execution: self.execution.clone(),
        }
    }
}

/// `GET /v1/roles` response, name-ordered.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleListResponse {
    pub roles: Vec<RoleRecord>,
}

/// `PUT /v1/roles/{name}` request. The path supplies the canonical name; an optional body
/// `name` is accepted only when it matches the path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PutRoleRequest {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<RoleName>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub prompt_key: Option<String>,
    #[serde(default)]
    pub space_id: Option<SpaceId>,
    #[serde(default)]
    pub priority: TaskPriority,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub routing: TaskRouting,
    #[serde(default)]
    pub execution: TaskExecution,
}

impl PutRoleRequest {
    /// Resolve the canonical Role definition for the requested path name.
    pub fn definition_for(&self, name: &RoleName) -> Result<RoleDefinition, RoleValidationError> {
        if self
            .name
            .as_ref()
            .is_some_and(|body_name| body_name != name)
        {
            return Err(RoleValidationError::NameMismatch);
        }
        let definition = RoleDefinition {
            name: name.clone(),
            description: self.description.clone(),
            prompt_key: self.prompt_key.clone(),
            space_id: self.space_id.clone(),
            priority: self.priority,
            tags: self.tags.clone(),
            routing: self.routing.clone(),
            execution: self.execution.clone(),
        };
        definition.validate()?;
        Ok(definition)
    }
}

/// `DELETE /v1/roles/{name}` response.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteRoleResponse {
    pub name: RoleName,
    pub removed: bool,
}

/// Rejection reasons for an invalid Role definition.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum RoleValidationError {
    #[error("{ROLE_NAME_RULE}")]
    InvalidName,
    #[error("the Role body name does not match the route")]
    NameMismatch,
    #[error("promptKey must be a valid named Prompt key")]
    InvalidPromptKey,
    #[error("invalid Role definition: {0}")]
    TaskDefinition(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn role_names_are_canonical_slugs() {
        for valid in ["reviewer", "pr-reviewer", "rust_dev", "release.1", "a"] {
            assert!(is_role_name(valid), "{valid}");
            assert_eq!(RoleName::new(valid).unwrap().as_str(), valid);
        }
        for invalid in [
            "", "Reviewer", "-review", "review/x", "review x", "review:x",
        ] {
            assert!(!is_role_name(invalid), "{invalid}");
            assert!(RoleName::new(invalid).is_err(), "{invalid}");
        }
        let too_long = "a".repeat(MAX_ROLE_NAME_CHARS + 1);
        assert!(!is_role_name(&too_long));
    }

    #[test]
    fn role_names_fit_the_automatic_role_tag_bound() {
        let max = "a".repeat(MAX_ROLE_NAME_CHARS);
        assert_eq!(MAX_ROLE_NAME_CHARS, 59);
        assert!(is_role_name(&max));
        assert_eq!(
            format!("role:{max}").chars().count(),
            crate::task::MAX_TAG_CHARS
        );
        assert!(!is_role_name(&"a".repeat(MAX_ROLE_NAME_CHARS + 1)));
    }

    #[test]
    fn role_tag_budget_includes_the_automatic_role_tag() {
        let name = RoleName::new("reviewer").unwrap();
        let base = RoleDefinition {
            name: name.clone(),
            description: String::new(),
            prompt_key: None,
            space_id: None,
            priority: TaskPriority::Normal,
            tags: Vec::new(),
            routing: TaskRouting::default(),
            execution: TaskExecution::default(),
        };
        let mut without_role_tag: Vec<String> = (0..crate::task::MAX_TAGS - 1)
            .map(|i| format!("tag-{i}"))
            .collect();
        let allowed = RoleDefinition {
            tags: without_role_tag.clone(),
            ..base.clone()
        };
        assert!(allowed.validate().is_ok());
        without_role_tag.push("extra".to_string());
        let too_many = RoleDefinition {
            tags: without_role_tag,
            ..base.clone()
        };
        assert!(matches!(
            too_many.validate(),
            Err(RoleValidationError::TaskDefinition(message)) if message == "too many tags"
        ));
        let mut with_role_tag: Vec<String> = (0..crate::task::MAX_TAGS - 1)
            .map(|i| format!("tag-{i}"))
            .collect();
        with_role_tag.push(format!("role:{name}"));
        let allowed_with_tag = RoleDefinition {
            tags: with_role_tag,
            ..base
        };
        assert!(allowed_with_tag.validate().is_ok());
    }

    #[test]
    fn role_validation_matches_task_routing_and_timeout_bounds() {
        let name = RoleName::new("reviewer").unwrap();
        let mut definition = RoleDefinition {
            name,
            description: String::new(),
            prompt_key: None,
            space_id: None,
            priority: TaskPriority::Normal,
            tags: Vec::new(),
            routing: TaskRouting::default(),
            execution: TaskExecution::default(),
        };
        definition.routing.preferred_executor_name = Some("codex-fast".into());
        definition.execution.timeout_seconds = Some(i64::MAX as u64 / 1_000);
        assert!(definition.validate().is_ok());

        definition.routing.preferred_executor_name = Some("Not An Alias".into());
        assert_eq!(
            definition.validate(),
            Err(RoleValidationError::TaskDefinition(
                crate::TaskValidationError::InvalidExecutorName.to_string()
            ))
        );
        definition.routing.preferred_executor_name = Some("codex-fast".into());

        for seconds in [i64::MAX as u64 / 1_000 + 1, u64::MAX] {
            definition.execution.timeout_seconds = Some(seconds);
            assert_eq!(
                definition.validate(),
                Err(RoleValidationError::TaskDefinition(
                    crate::TaskValidationError::TimeoutTooLong.to_string()
                ))
            );
        }
    }

    #[test]
    fn put_role_request_accepts_omitted_or_matching_name() {
        let name = RoleName::new("reviewer").unwrap();
        let request: PutRoleRequest =
            serde_json::from_str(r#"{"description":"Reviews changes","promptKey":"review"}"#)
                .unwrap();
        let definition = request.definition_for(&name).unwrap();
        assert_eq!(definition.name, name);
        assert_eq!(definition.description, "Reviews changes");
        assert_eq!(definition.prompt_key.as_deref(), Some("review"));

        let mismatched: PutRoleRequest = serde_json::from_str(r#"{"name":"other"}"#).unwrap();
        assert_eq!(
            mismatched.definition_for(&name),
            Err(RoleValidationError::NameMismatch)
        );
    }
}
