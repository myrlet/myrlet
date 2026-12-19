//! Stable HTTP error mapping and startup configuration failures.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{ErrorResponse, PathError};
use uuid::Uuid;

mod store;

const UNAUTHORIZED: &str = "invalid or missing bearer token";
const MISSING_AUTHORIZATION: &str = "missing Authorization header";
const MALFORMED_AUTHORIZATION: &str = "Authorization header must be \"Bearer <token>\"";
const INTERNAL: &str = "the hub could not complete the request";
/// Longest caller-facing `message` field the Hub echoes from a lower layer.
const MAX_MESSAGE_CHARS: usize = 512;

/// Bound one lower-layer message to a stable caller-facing length.
pub(crate) fn truncate_message(message: &str) -> String {
    if message.chars().count() <= MAX_MESSAGE_CHARS {
        return message.to_string();
    }
    message.chars().take(MAX_MESSAGE_CHARS).collect()
}

/// Optional corrective fields that only some failures carry.
#[derive(Debug, Clone, Default)]
struct ErrorDetails {
    /// Next action for a caller that never read the documentation.
    hint: Option<String>,
    /// Body field that was rejected.
    field: Option<String>,
    /// Query, path, or header parameter that was rejected.
    param: Option<String>,
}

/// One client-visible failure carrying a stable code and a fixed safe message.
#[derive(Debug, Clone)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    message: String,
    /// Boxed so the common `Result<_, ApiError>` stays small on every handler frame.
    details: Option<Box<ErrorDetails>>,
    /// Required permission tier for a `403`, when the failure is a tier denial.
    required_tier: Option<&'static str>,
    /// The caller's authenticated tier for a `403`, when it is a tier denial.
    current_tier: Option<&'static str>,
    /// The current Document revision on a `409 Conflict` optimistic-lock failure.
    revision: Option<u64>,
}

impl ApiError {
    pub fn new(status: StatusCode, code: &'static str, message: impl Into<String>) -> Self {
        Self {
            status,
            code,
            message: message.into(),
            details: None,
            required_tier: None,
            current_tier: None,
            revision: None,
        }
    }

    /// Caller-facing safe message, shared with in-process MCP tool failures.
    pub(crate) fn client_message(&self) -> &str {
        &self.message
    }

    /// HTTP status this error maps to.
    #[cfg(test)]
    pub fn status(&self) -> StatusCode {
        self.status
    }

    /// Stable machine code carried in the error body (for tests and diagnostics).
    #[cfg(test)]
    pub fn code(&self) -> &'static str {
        self.code
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "Unauthorized", UNAUTHORIZED)
    }

    /// No `Authorization` header was presented at all.
    pub fn missing_authorization() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            MISSING_AUTHORIZATION,
        )
    }

    /// An `Authorization` header was presented but is not `Bearer <token>`.
    pub fn malformed_authorization() -> Self {
        Self::new(
            StatusCode::UNAUTHORIZED,
            "Unauthorized",
            MALFORMED_AUTHORIZATION,
        )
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
            details: None,
            required_tier: Some(required_tier),
            current_tier: Some(current_tier),
            revision: None,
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

    /// A rejected body field: `field` names it and `hint` says how to correct it.
    pub fn invalid_field(
        field: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "InvalidInput", message)
            .with_field(field)
            .with_hint(hint)
    }

    /// A rejected query, path, or header parameter: `param` names it and `hint` says how to
    /// correct it.
    pub fn invalid_param(
        param: impl Into<String>,
        message: impl Into<String>,
        hint: impl Into<String>,
    ) -> Self {
        Self::new(StatusCode::BAD_REQUEST, "InvalidInput", message)
            .with_param(param)
            .with_hint(hint)
    }

    fn details_mut(&mut self) -> &mut ErrorDetails {
        self.details
            .get_or_insert_with(|| Box::new(ErrorDetails::default()))
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.details_mut().hint = Some(hint.into());
        self
    }

    /// Attach the current Document revision to a `409 Conflict` response.
    pub fn with_revision(mut self, revision: u64) -> Self {
        self.revision = Some(revision);
        self
    }

    pub fn with_field(mut self, field: impl Into<String>) -> Self {
        self.details_mut().field = Some(field.into());
        self
    }

    pub fn with_param(mut self, param: impl Into<String>) -> Self {
        self.details_mut().param = Some(param.into());
        self
    }

    /// The requested resource does not exist or is concealed from this caller.
    pub fn not_found() -> Self {
        Self::new(
            StatusCode::NOT_FOUND,
            "NotFound",
            "the requested resource does not exist",
        )
    }

    /// A Worker write arrived without the required `Myrlet-Connection-Id` header.
    pub fn missing_connection_id() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "StaleWrite",
            "missing Myrlet-Connection-Id header",
        )
    }

    /// The Worker's presented token was replaced by a newer live session.
    pub fn superseded_connection() -> Self {
        Self::new(
            StatusCode::CONFLICT,
            "StaleWrite",
            "the connection token was superseded",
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

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = self.status;
        // A request id correlates a server-side failure with its Hub log; a caller error is
        // self-explanatory and gets no id.
        let request_id = status
            .is_server_error()
            .then(|| format!("req_{}", Uuid::new_v4().simple()));
        if let Some(request_id) = &request_id {
            tracing::error!(
                request_id = %request_id,
                code = self.code,
                message = %self.message,
                "request failed"
            );
        }
        let details = self.details.unwrap_or_default();
        let body = ErrorResponse {
            error: self.code.to_string(),
            message: self.message,
            hint: details.hint,
            field: details.field,
            param: details.param,
            request_id,
            required_tier: self.required_tier.map(str::to_string),
            current_tier: self.current_tier.map(str::to_string),
            revision: self.revision,
        };
        (status, Json(body)).into_response()
    }
}

/// Startup configuration failure; never echoes secret material.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("bind address {0:?} is not a valid socket address")]
    InvalidBindAddr(String),
    #[error("archiveRetentionDays must be a positive number of days")]
    InvalidArchiveRetentionDays,
    #[error("invalid webhook configuration: {0}")]
    InvalidWebhook(String),
    #[error("invalid mcp configuration: {0}")]
    InvalidMcp(String),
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
