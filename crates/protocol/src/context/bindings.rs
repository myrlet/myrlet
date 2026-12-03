//! Canonical binding scopes and the replacement request for their name lists.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};

use crate::id::{is_workspace_id, WorkerId, WorkspaceId};

use super::validation::{validate_name, ContextValidationError};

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

/// Validate a binding scope against a concrete Workspace identifier.
pub fn is_workspace_scope_id(raw: &str) -> Option<WorkspaceId> {
    parse_binding_scope(raw).ok().and_then(|scope| match scope {
        BindingScope::Workspace(id) if is_workspace_id(id.as_str()) => Some(id),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(BindingScope::parse("hub?x=1").is_none());
        assert!(BindingScope::parse("workspace:release-1#fragment").is_none());
    }
}
