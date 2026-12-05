//! Stable HTTP error mapping and startup configuration failures.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use myrlet_protocol::{ErrorResponse, PathError};
use myrlet_store::StoreError;

const UNAUTHORIZED: &str = "invalid or missing bearer token";
const INTERNAL: &str = "the hub could not complete the request";

/// One client-visible failure carrying a stable code and a fixed safe message.
#[derive(Debug, Clone)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    /// Required permission tier for a `403`, when the failure is a tier denial.
    required_tier: Option<&'static str>,
    /// The caller's authenticated tier for a `403`, when it is a tier denial.
    current_tier: Option<&'static str>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            required_tier: None,
            current_tier: None,
        }
    }

    /// HTTP status this error maps to.
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Stable machine code carried in the error body (for tests and diagnostics).
    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Unauthorized", UNAUTHORIZED)
    }

    /// A valid credential whose permission tier is insufficient.
    ///
    /// The required and current tiers are named only for an already-authenticated caller,
    /// so this never discloses whether a protected resource exists.
    pub fn forbidden(
        message: impl Into<String>,
        current_tier: &'static str,
        required_tier: &'static str,
    ) -> Self {
        Self {
            status: StatusCode::FORBIDDEN,
            code: "Forbidden",
            message: message.into(),
            required_tier: Some(required_tier),
            current_tier: Some(current_tier),
        }
    }

    pub fn method_not_allowed() -> Self {
        Self::new(
            StatusCode::METHOD_NOT_ALLOWED,
            "MethodNotAllowed",
            "the method is not allowed for this route",
        )
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "BadRequest", message)
    }

    /// The requested resource does not exist or is concealed from this caller.
    pub fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "NotFound",
            "the requested resource does not exist",
        )
    }

    /// The presented connection token is no longer current.
    pub fn stale_write() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "StaleWrite",
            "a missing or superseded connection token was rejected",
        )
    }

    pub fn payload_too_large() -> Self {
        Self::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "PayloadTooLarge",
            "the request body exceeds the configured limit",
        )
    }

    pub fn request_timeout() -> Self {
        Self::new(
            StatusCode::REQUEST_TIMEOUT,
            "RequestTimeout",
            "the request exceeded the configured timeout",
        )
    }

    pub fn service_unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "ServiceUnavailable",
            "the hub is not accepting new commands",
        )
    }

    pub fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "InternalError", INTERNAL)
    }
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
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
            StoreError::WorkspaceExists => (
                StatusCode::CONFLICT,
                "WorkspaceExists",
                "a workspace with this id already exists",
            ),
            StoreError::WorkspaceInUse => (
                StatusCode::CONFLICT,
                "WorkspaceInUse",
                "a task still references this workspace",
            ),
            StoreError::WorkspaceProtected => (
                StatusCode::CONFLICT,
                "WorkspaceProtected",
                "the general workspace cannot be deleted",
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
            StoreError::ContextSnapshotTooLarge { size, limit } => {
                return Self::new(
                    StatusCode::CONFLICT,
                    "ContextSnapshotTooLarge",
                    format!(
                        "the resolved context snapshot is {size} bytes, exceeding the {limit} byte limit"
                    ),
                );
            }
            StoreError::ArchiveOffsetGap => (
                StatusCode::CONFLICT,
                "ArchiveOffsetGap",
                "the archive chunk offset leaves a gap; resume from the acknowledged offset",
            ),
            StoreError::ArchiveConflict => (
                StatusCode::CONFLICT,
                "ArchiveConflict",
                "the archive chunk conflicts with already accepted bytes",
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
            StoreError::ArtifactOffsetGap => (
                StatusCode::CONFLICT,
                "ArtifactOffsetGap",
                "the Artifact chunk offset leaves a gap; resume from the acknowledged offset",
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
                "the Artifact or chunk exceeds a fixed size bound",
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
            StoreError::InvalidInput(_) => (
                StatusCode::BAD_REQUEST,
                "InvalidInput",
                "the request is not valid",
            ),
            StoreError::CursorExpired => (
                StatusCode::GONE,
                "CursorExpired",
                "the event cursor is older than the retained window; reload the snapshot",
            ),
            StoreError::Unauthorized => (StatusCode::UNAUTHORIZED, "Unauthorized", UNAUTHORIZED),
            internal => {
                tracing::error!(error = %internal, "internal store failure");
                (StatusCode::INTERNAL_SERVER_ERROR, "InternalError", INTERNAL)
            }
        };
        Self::new(status, code, message)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status;
        let body = ErrorResponse {
            error: self.code.to_string(),
            message: self.message,
            required_tier: self.required_tier.map(str::to_string),
            current_tier: self.current_tier.map(str::to_string),
        };
        (status, Json(body)).into_response()
    }
}

/// Startup configuration failure; never echoes secret material.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("MYRLET_ADMIN_TOKEN must be set to a non-empty value")]
    MissingAdminToken,
    #[error("bind address {0:?} is not a valid socket address")]
    InvalidBindAddr(String),
    #[error("hub/hub.yaml is not valid YAML: {message}")]
    Yaml {
        path: std::path::PathBuf,
        message: String,
    },
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Path(#[from] PathError),
}
