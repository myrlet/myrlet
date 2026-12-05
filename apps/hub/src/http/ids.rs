//! Identifier validation at the HTTP boundary.
//!
//! A path identifier is syntax, not authority: a malformed one is `400 InvalidInput`, while
//! a syntactically valid but out-of-scope one still follows the handler's concealment rule
//! (`404` for a Worker outside its read boundary). Every helper runs after authentication.

use myrlet_protocol::{is_deliverable_id, is_workspace_id, TaskId, WorkerId};

use crate::error::ApiError;

/// Bound one path segment to a Task identifier before it reaches the store.
pub fn task_id(raw: String) -> Result<TaskId, ApiError> {
    let id = TaskId::new(raw);
    if id.is_valid_segment() {
        return Ok(id);
    }
    Err(ApiError::invalid_param(
        "taskId",
        "taskId is not a valid identifier",
        "task ids are 1-128 chars of A-Z a-z 0-9 . _ - and are not \".\" or \"..\"",
    ))
}

/// Bound one path segment to a canonical `wkr_` + 12 Crockford Base32 Worker identifier.
pub fn worker_id(raw: String) -> Result<WorkerId, ApiError> {
    let id = WorkerId::new(raw);
    if id.is_canonical() {
        return Ok(id);
    }
    Err(ApiError::invalid_param(
        "workerId",
        "workerId is not a canonical worker identifier",
        "worker ids are \"wkr_\" followed by 12 Crockford Base32 characters",
    ))
}

/// Bound one path segment to a stable Workspace identifier.
pub fn workspace_id(raw: String) -> Result<myrlet_protocol::WorkspaceId, ApiError> {
    if is_workspace_id(&raw) {
        return Ok(myrlet_protocol::WorkspaceId::new(raw));
    }
    Err(ApiError::invalid_param(
        "workspaceId",
        "workspaceId is not a valid workspace identifier",
        "workspace ids are 1-64 characters of A-Z a-z 0-9 . _ : + -",
    ))
}

/// Bound one path segment to an opaque Artifact identifier.
pub fn artifact_id(raw: String) -> Result<String, ApiError> {
    deliverable_id(raw, "artifactId")
}

/// Bound one path segment to an opaque Link identifier.
pub fn link_id(raw: String) -> Result<String, ApiError> {
    deliverable_id(raw, "linkId")
}

/// Bound one path segment to an Artifact or Link identifier, naming its route parameter.
fn deliverable_id(raw: String, param: &'static str) -> Result<String, ApiError> {
    if is_deliverable_id(&raw) {
        return Ok(raw);
    }
    Err(ApiError::invalid_param(
        param,
        format!("{param} is not a valid Artifact or Link identifier"),
        "ids are 1-64 lowercase letters, digits, '_' or '-', starting with a letter",
    ))
}
