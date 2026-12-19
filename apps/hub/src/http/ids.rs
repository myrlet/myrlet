//! Identifier validation at the HTTP boundary.
//!
//! A path identifier is syntax, not authority: a malformed one is `400 InvalidInput`, while
//! a syntactically valid but out-of-scope one still follows the handler's concealment rule
//! (`404` for a Worker outside its read boundary). Every helper runs after authentication.

use protocol::{is_deliverable_id, is_message_id, is_space_id, RoleName, TaskId, WorkerId};

use crate::error::ApiError;

/// Bound one path segment to a valid `hub.yaml` webhook identifier.
pub fn webhook_id(raw: String) -> Result<String, ApiError> {
    if protocol::is_webhook_id(&raw) {
        return Ok(raw);
    }
    Err(ApiError::invalid_param(
        "webhookId",
        "webhookId is not a valid webhook identifier",
        "webhook ids match [a-z0-9][a-z0-9._-]* and are at most 64 characters",
    ))
}

/// Bound one path segment to a canonical Task identifier before it reaches the store.
pub fn task_id(raw: String) -> Result<TaskId, ApiError> {
    TaskId::new(raw).map_err(|_| {
        ApiError::invalid_param(
            "taskId",
            "taskId is not a canonical task identifier",
            "task ids are 16 uppercase Crockford Base32 characters",
        )
    })
}

/// Bound one path segment to an opaque Inbox message identifier.
pub fn message_id(raw: String) -> Result<String, ApiError> {
    if is_message_id(&raw) {
        return Ok(raw);
    }
    Err(ApiError::invalid_param(
        "messageId",
        "messageId is not a valid Inbox message identifier",
        "message ids are msg_ followed by 32 lowercase hex characters",
    ))
}

/// Bound one path segment to a canonical Worker identifier.
pub fn worker_id(raw: String) -> Result<WorkerId, ApiError> {
    WorkerId::new(raw).map_err(|_| {
        ApiError::invalid_param(
            "workerId",
            "workerId is not a canonical worker identifier",
            "worker ids are 16 uppercase Crockford Base32 characters",
        )
    })
}

/// Bound one path segment to a stable Space identifier.
pub fn space_id(raw: String) -> Result<protocol::SpaceId, ApiError> {
    if is_space_id(&raw) {
        return Ok(protocol::SpaceId::new(raw));
    }
    Err(ApiError::invalid_param(
        "spaceId",
        "spaceId is not a valid space identifier",
        "space ids are 1-64 characters of A-Z a-z 0-9 . _ : + -",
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

/// Bound one path segment to a canonical Role name.
pub fn role_name(raw: String) -> Result<RoleName, ApiError> {
    RoleName::new(&raw).map_err(|error| {
        ApiError::invalid_param(
            "name",
            format!("name is not a valid Role name: {error}"),
            "Role names are 1-64 lowercase ASCII letters, digits, '.', '_', or '-'",
        )
    })
}

/// Bound one path segment to a canonical Schedule identifier before it reaches the store.
pub fn schedule_id(raw: String) -> Result<protocol::ScheduleId, ApiError> {
    protocol::ScheduleId::new(raw).map_err(|_| {
        ApiError::invalid_param(
            "scheduleId",
            "scheduleId is not a canonical schedule identifier",
            "schedule ids are 16 uppercase Crockford Base32 characters",
        )
    })
}

/// Bound one path segment to a canonical coordinator Document ID.
pub fn document_id(raw: String) -> Result<String, ApiError> {
    protocol::DocumentSlot::parse(&raw)
        .map(|slot| slot.id())
        .ok_or_else(|| {
            ApiError::invalid_param(
                "documentId",
                "documentId is not a valid Document ID",
                "document ids are hub:memory, space:<space-id>:board, or space:<space-id>:memory",
            )
        })
}
