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
        let error = match error {
            StoreError::ScheduleOwnerRequired => {
                return Self::new(StatusCode::FORBIDDEN, "Forbidden", error.to_string());
            }
            StoreError::InvalidInput(message) => {
                return Self::new(
                    StatusCode::BAD_REQUEST,
                    "InvalidInput",
                    truncate_message(&message),
                );
            }
            other => other,
        };
        let (status, code, message) = match error {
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
            StoreError::OwnerTierRequired => {
                return Self::forbidden(
                    "the owner or admin tier is required for coordination",
                    "worker",
                    "owner",
                );
            }
            StoreError::NotTaskOwner => (
                StatusCode::FORBIDDEN,
                "NotTaskOwner",
                "the worker is not the owner of this task or one of its ancestors",
            ),
            StoreError::SpaceAccessDenied => (
                StatusCode::FORBIDDEN,
                "Forbidden",
                "the worker is not granted execute access to this task's Space",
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
            StoreError::InvalidInput(_) | StoreError::ScheduleOwnerRequired => {
                unreachable!("handled before the fixed-message match")
            }
            StoreError::Unauthorized => (StatusCode::UNAUTHORIZED, "Unauthorized", UNAUTHORIZED),
            StoreError::Forbidden => (
                StatusCode::FORBIDDEN,
                "Forbidden",
                "this operation is not available to the authenticated principal",
            ),
            StoreError::DeviceDenied => (
                StatusCode::FORBIDDEN,
                "DeviceAuthorizationDenied",
                "the device authorization request was denied",
            ),
            StoreError::DeviceExpired => (
                StatusCode::GONE,
                "DeviceAuthorizationExpired",
                "the device authorization request expired",
            ),
            StoreError::DeviceConsumed => (
                StatusCode::GONE,
                "DeviceAuthorizationConsumed",
                "the device authorization request was already redeemed",
            ),
            StoreError::RateLimited => (
                StatusCode::TOO_MANY_REQUESTS,
                "DeviceAuthorizationRateLimited",
                "too many device authorization requests; retry in a minute",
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
