//! Client-side error surface: stable codes, retry hints, and HTTP body mapping.

use std::fmt;

use protocol::ErrorResponse;
use thiserror::Error;

/// The Hub's structured corrective fields for a rejected request.
///
/// Boxed behind [`ClientError::Http`] so the common `Result` stays small across every
/// client call, and absent entirely when the Hub returned no decodable body.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct HttpDetail {
    /// Suggested remediation, when the Hub can name one.
    pub hint: Option<Box<str>>,
    /// The request field the Hub rejected, when it names one.
    pub field: Option<Box<str>>,
    /// The query, path, or header parameter the Hub rejected, when it names one.
    pub param: Option<Box<str>>,
    /// Correlates a `5xx` response with the Hub log; absent on every `4xx`.
    pub request_id: Option<Box<str>>,
    /// The caller's tier when the Hub rejected a tier-gated request.
    pub current_tier: Option<Box<str>>,
}

/// The Hub's structured description of a rejected `401`.
///
/// The Hub distinguishes a missing header, a malformed scheme, and an unknown credential
/// while still never naming a permission tier, so the client can replay the same split.
#[derive(Clone, PartialEq, Eq)]
pub struct UnauthorizedDetail {
    pub code: String,
    pub message: String,
    pub hint: Option<Box<str>>,
}

/// Everything that can go wrong while talking to a Hub.
#[derive(Clone, PartialEq, Eq, Error)]
pub enum ClientError {
    #[error("invalid Hub URL: {0}")]
    InvalidUrl(String),
    #[error("invalid argument: {0}")]
    InvalidArgument(String),
    #[error("Hub returned {status} ({code}): {message}")]
    Http {
        status: u16,
        code: String,
        message: String,
        /// Hub-supplied corrective and correlation fields, when it sent any.
        detail: Option<Box<HttpDetail>>,
    },
    /// The rejected `Authorization` header, when the Hub described the failure. `None` when
    /// the Hub returned no structured body, so the credential was simply refused.
    #[error("Hub rejected the bearer credential")]
    Unauthorized(Option<Box<UnauthorizedDetail>>),
    #[error("transport failure: {0}")]
    Transport(String),
    #[error("could not decode a Hub response: {0}")]
    Decode(String),
    /// Writing or flushing the caller-provided output sink failed. The Hub response was
    /// fine, so retrying the network request cannot fix it.
    #[error("local output write failed: {0}")]
    Write(String),
    #[error("SSE stream exceeded the bounded buffer")]
    StreamOverflow,
}

// Keep structured remediation available to the operator, not in debug logs.
impl fmt::Debug for HttpDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HttpDetail").finish_non_exhaustive()
    }
}

impl fmt::Debug for UnauthorizedDetail {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UnauthorizedDetail").finish_non_exhaustive()
    }
}

impl fmt::Debug for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Http { status, .. } => f
                .debug_struct("Http")
                .field("status", status)
                .finish_non_exhaustive(),
            Self::Unauthorized(_) => f.write_str("Unauthorized(..)"),
            Self::InvalidUrl(_) => f.write_str("InvalidUrl(..)"),
            Self::InvalidArgument(_) => f.write_str("InvalidArgument(..)"),
            Self::Transport(_) => f.write_str("Transport(..)"),
            Self::Decode(_) => f.write_str("Decode(..)"),
            Self::Write(_) => f.write_str("Write(..)"),
            Self::StreamOverflow => f.write_str("StreamOverflow"),
        }
    }
}

impl ClientError {
    /// The Hub's corrective fields for an HTTP failure, when it sent a decodable body.
    pub fn http_detail(&self) -> Option<&HttpDetail> {
        match self {
            Self::Http { detail, .. } => detail.as_deref(),
            _ => None,
        }
    }

    /// Only transport blips and the shared transient HTTP status set are worth retrying.
    ///
    /// A `500` stays non-retryable here: Hub command callers hand it to their own recovery
    /// path instead of blindly replaying, while Worker reporting retries every `5xx`.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Http { status, .. } => http_transport::is_retryable_status(*status),
            _ => false,
        }
    }

    /// Map a non-success HTTP response onto a [`ClientError`], preferring the Hub error body.
    ///
    /// A `401` keeps its decoded body so the Hub's missing-header / malformed-scheme /
    /// unknown-credential distinction survives; without a usable body it stays the plain
    /// credential refusal.
    pub fn from_http_response(status: u16, body: &[u8]) -> Self {
        let decoded = serde_json::from_slice::<ErrorResponse>(body).ok();
        if status == 401 {
            return match decoded {
                Some(error) => Self::Unauthorized(Some(Box::new(UnauthorizedDetail {
                    code: error.error,
                    message: error.message,
                    hint: error.hint.map(String::into_boxed_str),
                }))),
                None => Self::Unauthorized(None),
            };
        }
        match decoded {
            Some(error) => {
                let message = match &error.current_tier {
                    Some(tier) => format!("{} (current tier: {tier})", error.message),
                    None => error.message,
                };
                let detail = HttpDetail {
                    hint: error.hint.map(String::into_boxed_str),
                    field: error.field.map(String::into_boxed_str),
                    param: error.param.map(String::into_boxed_str),
                    request_id: error.request_id.map(String::into_boxed_str),
                    current_tier: error.current_tier.map(String::into_boxed_str),
                };
                let detail = has_detail(&detail).then(|| Box::new(detail));
                Self::Http {
                    status,
                    code: error.error,
                    message,
                    detail,
                }
            }
            None => Self::Http {
                status,
                code: status_code(status).to_string(),
                message: format!("Hub returned HTTP {status}"),
                detail: None,
            },
        }
    }
}

/// Whether any corrective field is present, so an empty detail is not allocated.
fn has_detail(detail: &HttpDetail) -> bool {
    detail.hint.is_some()
        || detail.field.is_some()
        || detail.param.is_some()
        || detail.request_id.is_some()
        || detail.current_tier.is_some()
}

/// Stable code used when the Hub error body is absent or not decodable.
fn status_code(status: u16) -> &'static str {
    match status {
        400 => "BadRequest",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "NotFound",
        408 => "RequestTimeout",
        409 => "Conflict",
        410 => "Gone",
        413 => "PayloadTooLarge",
        429 => "TooManyRequests",
        500 => "InternalError",
        502 => "BadGateway",
        503 => "Unavailable",
        504 => "GatewayTimeout",
        _ => "HttpError",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_errors_keep_the_current_tier() {
        let error = ClientError::from_http_response(
            403,
            br#"{"error":"Forbidden","message":"owner tier required","requiredTier":"owner","currentTier":"worker"}"#,
        );
        let ClientError::Http { message, .. } = &error else {
            panic!("expected an HTTP error");
        };
        assert_eq!(
            error
                .http_detail()
                .and_then(|detail| detail.current_tier.as_deref()),
            Some("worker")
        );
        assert!(message.contains("owner tier required"), "{message}");
        assert!(message.contains("current tier: worker"), "{message}");
    }

    #[test]
    fn structured_error_fields_are_parsed() {
        let error = ClientError::from_http_response(
            400,
            br#"{"error":"InvalidInput","message":"limit must be between 1 and 2000, got 0",
                 "hint":"use 1..=2000","field":"limit","param":"limit"}"#,
        );
        let detail = error.http_detail().expect("expected an HTTP detail");
        assert_eq!(detail.hint.as_deref(), Some("use 1..=2000"));
        assert_eq!(detail.field.as_deref(), Some("limit"));
        assert_eq!(detail.param.as_deref(), Some("limit"));
    }

    #[test]
    fn a_structured_401_keeps_the_hub_message_and_a_5xx_keeps_its_request_id() {
        let error = ClientError::from_http_response(
            401,
            br#"{"error":"Unauthorized","message":"missing Authorization header"}"#,
        );
        let ClientError::Unauthorized(Some(detail)) = &error else {
            panic!("expected a structured unauthorized error: {error:?}");
        };
        assert_eq!(detail.message, "missing Authorization header");
        assert_eq!(error.to_string(), "Hub rejected the bearer credential");

        // No usable body still refuses the credential, just without detail.
        assert_eq!(
            ClientError::from_http_response(401, b"not json"),
            ClientError::Unauthorized(None)
        );

        let error = ClientError::from_http_response(
            500,
            br#"{"error":"InternalError","message":"the hub could not complete the request",
                 "requestId":"req_9"}"#,
        );
        assert!(matches!(&error, ClientError::Http { .. }));
        assert_eq!(
            error
                .http_detail()
                .and_then(|detail| detail.request_id.as_deref()),
            Some("req_9")
        );
    }

    #[test]
    fn client_retry_classification_matches_the_command_transport_contract() {
        let http = |status| ClientError::Http {
            status,
            code: String::new(),
            message: String::new(),
            detail: None,
        };
        for status in [408, 429, 502, 503, 504] {
            assert!(http(status).is_retryable(), "status {status}");
        }
        for status in [400, 401, 403, 404, 409, 410, 413, 500, 501] {
            assert!(!http(status).is_retryable(), "status {status}");
        }
        assert!(ClientError::Transport("connection reset".into()).is_retryable());
        for error in [
            ClientError::Decode("bad body".into()),
            ClientError::Write("disk full".into()),
            ClientError::InvalidUrl("bad url".into()),
            ClientError::InvalidArgument("bad argument".into()),
            ClientError::StreamOverflow,
            ClientError::Unauthorized(None),
        ] {
            assert!(!error.is_retryable(), "{error:?}");
        }
    }

    #[test]
    fn malformed_and_extended_error_bodies_do_not_leak_unrecognized_values() {
        let malformed = ClientError::from_http_response(400, b"private-marker is not JSON");
        assert!(matches!(&malformed, ClientError::Http { status: 400, .. }));
        assert!(!format!("{malformed:?} {malformed}").contains("private-marker"));

        let extended = ClientError::from_http_response(
            400,
            br#"{"error":"InvalidInput","message":"safe message","privateMarker":"private-marker"}"#,
        );
        assert!(format!("{extended}").contains("safe message"));
        assert!(!format!("{extended:?} {extended}").contains("private-marker"));
    }
}
