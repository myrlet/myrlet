//! Mapping from typed storage failures to client-visible HTTP errors.
//!
//! Caller-caused validation carries the store's own corrective text, bounded to a stable
//! caller-facing length; every other variant maps to a fixed safe message, and an internal
//! cause is logged rather than echoed.

use axum::http::StatusCode;
use store::StoreError;

use super::{truncate_message, ApiError, INTERNAL, UNAUTHORIZED};

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        let (status, code, message) = match error {
            StoreError::InvalidInput(message) => {
                return Self::new(
                    StatusCode::BAD_REQUEST,
                    "InvalidInput",
                    truncate_message(&message),
                );
            }
            StoreError::NotFound => return Self::not_found(),
            StoreError::IdempotencyConflict => (
                StatusCode::CONFLICT,
                "IdempotencyConflict",
                "the Idempotency-Key was reused with a different request",
            ),
            StoreError::AlreadyClaimed => (
                StatusCode::CONFLICT,
                "AlreadyClaimed",
                "the task is already claimed",
            ),
            StoreError::SlotOccupied => (
                StatusCode::CONFLICT,
                "SlotOccupied",
                "the Slot already holds an active claim",
            ),
            StoreError::InvalidTransition => (
                StatusCode::CONFLICT,
                "InvalidTransition",
                "the task cannot make this transition",
            ),
            StoreError::StaleWrite => (
                StatusCode::CONFLICT,
                "StaleObservation",
                "an older report observation stamp was rejected",
            ),
            // A lifecycle sequence that skips a value or reuses one with different evidence is
            // a conflict, never applied out of order.
            StoreError::LifecycleGap => (
                StatusCode::CONFLICT,
                "InvalidTransition",
                "the lifecycle report skipped a sequence number",
            ),
            StoreError::LifecycleConflict => (
                StatusCode::CONFLICT,
                "InvalidTransition",
                "the lifecycle report conflicts with stored evidence",
            ),
            StoreError::CapabilityExists => (
                StatusCode::CONFLICT,
                "CapabilityExists",
                "a capability with this name already exists",
            ),
            StoreError::CapabilityInUse => (
                StatusCode::CONFLICT,
                "CapabilityInUse",
                "a non-terminal task still requires this capability",
            ),
            StoreError::SpaceExists => (
                StatusCode::CONFLICT,
                "SpaceExists",
                "a space with this id already exists",
            ),
            StoreError::SpaceInUse => (
                StatusCode::CONFLICT,
                "SpaceInUse",
                "a task still references this space",
            ),
            StoreError::SpaceProtected => (
                StatusCode::CONFLICT,
                "SpaceProtected",
                "the general space cannot be deleted",
            ),
            StoreError::WebhookExists => (
                StatusCode::CONFLICT,
                "WebhookExists",
                "a webhook with this id already exists",
            ),
            StoreError::WebhookLimitExceeded => (
                StatusCode::CONFLICT,
                "WebhookLimitExceeded",
                "the Hub already has the maximum number of dynamic webhooks",
            ),
            StoreError::EventSubscriptionLimitExceeded { .. } => (
                StatusCode::SERVICE_UNAVAILABLE,
                "EventSubscriptionLimitExceeded",
                "the Hub reached the active MCP Event subscription limit",
            ),
            StoreError::OwnerTierRequired => {
                return Self::forbidden(
                    "the owner or admin tier is required for Task management",
                    "worker",
                    "owner",
                );
            }
            StoreError::NotTaskOwner => (
                StatusCode::FORBIDDEN,
                "NotTaskOwner",
                "the worker does not hold collaborate access to this task's Space",
            ),
            StoreError::SpaceAccessDenied => (
                StatusCode::FORBIDDEN,
                "Forbidden",
                "the worker is not granted collaborate access to this task's Space",
            ),
            StoreError::ContextSnapshotTooLarge { size, limit } => {
                return Self::new(
                    StatusCode::CONFLICT,
                    "ContextSnapshotTooLarge",
                    format!(
                        "the resolved context snapshot is {size} bytes, exceeding the {limit} byte limit"
                    ),
                );
            }
            StoreError::DocumentConflict { current_revision } => {
                return Self::new(
                    StatusCode::CONFLICT,
                    "Conflict",
                    format!("document revision conflict; current revision is {current_revision}"),
                )
                .with_revision(current_revision);
            }
            StoreError::ArchiveConflict => (
                StatusCode::CONFLICT,
                "ArchiveConflict",
                "the archive conflicts with already confirmed content",
            ),
            StoreError::ArchiveTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "ArchiveTooLarge",
                "the archive exceeds the fixed compressed or uncompressed size bound",
            ),
            StoreError::ArchiveVerificationFailed => (
                StatusCode::CONFLICT,
                "ArchiveVerificationFailed",
                "the declared archive length or checksum does not match the uploaded stream",
            ),
            StoreError::ArtifactConflict => (
                StatusCode::CONFLICT,
                "ArtifactConflict",
                "the Artifact ID was reused with different metadata or bytes",
            ),
            StoreError::ArtifactVerificationFailed => (
                StatusCode::CONFLICT,
                "ArtifactVerificationFailed",
                "the declared Artifact length or checksum does not match the uploaded bytes",
            ),
            StoreError::ArtifactLimitExceeded => (
                StatusCode::CONFLICT,
                "ArtifactLimitExceeded",
                "the Task already has the maximum number of Artifacts",
            ),
            StoreError::ArtifactTooLarge => (
                StatusCode::PAYLOAD_TOO_LARGE,
                "ArtifactTooLarge",
                "the Artifact or aggregate Task total exceeds a fixed size bound",
            ),
            StoreError::LinkConflict => (
                StatusCode::CONFLICT,
                "LinkConflict",
                "the Link ID was reused with different metadata",
            ),
            StoreError::LinkLimitExceeded => (
                StatusCode::CONFLICT,
                "LinkLimitExceeded",
                "the Task already has the maximum number of Links",
            ),
            StoreError::InboxAlreadyAnswered => (
                StatusCode::CONFLICT,
                "InboxAlreadyAnswered",
                "the Inbox decision request already has an answer",
            ),
            StoreError::InboxWithdrawn => (
                StatusCode::CONFLICT,
                "InboxWithdrawn",
                "the Inbox decision request was withdrawn",
            ),
            StoreError::SourceRoundNotFound => {
                return Self::new(
                    StatusCode::BAD_REQUEST,
                    "InvalidInput",
                    "the source Round does not belong to this Task",
                )
                .with_field("sourceRoundNumber");
            }
            StoreError::Unauthorized => (StatusCode::UNAUTHORIZED, "Unauthorized", UNAUTHORIZED),
            StoreError::Forbidden => (
                StatusCode::FORBIDDEN,
                "Forbidden",
                "this operation is not available to the authenticated principal",
            ),
            StoreError::CannotRevokeOwnCredential => (
                StatusCode::FORBIDDEN,
                "CannotRevokeOwnCredential",
                "a remote admin cannot revoke the credential authenticating the request",
            ),
            StoreError::WebAdminTokenNotProvisioned => (
                StatusCode::CONFLICT,
                "WebAdminTokenNotProvisioned",
                "no Web Admin Token is provisioned; create one with Local Root",
            ),
            StoreError::Internal(cause) => {
                tracing::error!(%cause, "internal store failure");
                (StatusCode::INTERNAL_SERVER_ERROR, "InternalError", INTERNAL)
            }
            other => {
                tracing::error!(error = %other, "internal store failure");
                (StatusCode::INTERNAL_SERVER_ERROR, "InternalError", INTERNAL)
            }
        };
        let message = truncate_message(message);
        Self::new(status, code, message)
    }
}
