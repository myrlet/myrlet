//! Client-side error surface: stable codes, retry hints, and HTTP body mapping.

use protocol::ErrorResponse;
use thiserror::Error;

/// The Hub's structured corrective fields for a rejected request.
///
/// Boxed behind [`ClientError::Http`] so the common `Result` stays small across every
/// client call, and absent entirely when the Hub returned no decodable body.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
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
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnauthorizedDetail {
    pub code: String,
    pub message: String,
    pub hint: Option<Box<str>>,
}

/// Everything that can go wrong while talking to a Hub.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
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
    #[error("event cursor is older than the retained window; reload the snapshot")]
    CursorExpired,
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

impl ClientError {
    /// The Hub's corrective fields for an HTTP failure, when it sent a decodable body.
    pub fn http_detail(&self) -> Option<&HttpDetail> {
        match self {
            Self::Http { detail, .. } => detail.as_deref(),
            _ => None,
        }
    }

    /// Only transport blips, server-side unavailability, and timeouts are worth retrying.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Http { status, .. } => matches!(*status, 408 | 429 | 502 | 503 | 504),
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
            // Only the event-log cursor code maps to the re-anchor convenience error. A 410
            // that names a terminal Device Authorization state stays an ordinary HTTP error so
            // `myrlet login` can report that state instead of a cursor-expiry message.
            Some(error) if status == 410 && error.error == "CursorExpired" => Self::CursorExpired,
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
    fn a_410_only_becomes_cursor_expired_for_the_cursor_code() {
        for code in ["DeviceAuthorizationExpired", "DeviceAuthorizationConsumed"] {
            let body = format!(r#"{{"error":"{code}","message":"terminal device state"}}"#);
            let error = ClientError::from_http_response(410, body.as_bytes());
            let ClientError::Http {
                status,
                code: actual,
                ..
            } = &error
            else {
                panic!("expected an HTTP error for {code}: {error:?}");
            };
            assert_eq!(*status, 410);
            assert_eq!(actual, code);
        }

        assert_eq!(
            ClientError::from_http_response(
                410,
                br#"{"error":"CursorExpired","message":"cursor expired"}"#
            ),
            ClientError::CursorExpired
        );
        // A 410 without a decodable body is an ordinary HTTP error: the cursor shortcut is
        // reserved for the explicit `CursorExpired` code, so a future or unrelated 410 can
        // never be misreported as cursor expiry.
        let error = ClientError::from_http_response(410, b"not json");
        let ClientError::Http {
            status,
            code: fallback,
            ..
        } = &error
        else {
            panic!("expected an ordinary HTTP error for a body-less 410: {error:?}");
        };
        assert_eq!(*status, 410);
        assert_eq!(fallback, "Gone");
        assert_ne!(error, ClientError::CursorExpired);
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
}
