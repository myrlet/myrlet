//! Client-side error surface: stable codes, retry hints, and HTTP body mapping.

use myrlet_protocol::ErrorResponse;
use thiserror::Error;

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
        /// Hub-supplied remediation hint, when the Hub included one.
        hint: Option<Box<str>>,
        /// Hub-supplied offending request field, when the Hub named one.
        field: Option<Box<str>>,
        /// Hub-supplied offending request parameter, when the Hub named one.
        param: Option<Box<str>>,
        /// The caller's tier when the Hub rejected a tier-gated request.
        current_tier: Option<Box<str>>,
    },
    #[error("event cursor is older than the retained window; reload the snapshot")]
    CursorExpired,
    #[error("Hub rejected the bearer credential")]
    Unauthorized,
    #[error("transport failure: {0}")]
    Transport(String),
    #[error("could not decode a Hub response: {0}")]
    Decode(String),
    #[error("SSE stream exceeded the bounded buffer")]
    StreamOverflow,
}

impl ClientError {
    /// Only transport blips, server-side unavailability, and timeouts are worth retrying.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Http { status, .. } => matches!(*status, 408 | 429 | 502 | 503 | 504),
            _ => false,
        }
    }

    /// Map a non-success HTTP response onto a [`ClientError`], preferring the Hub error body.
    pub fn from_http_response(status: u16, body: &[u8]) -> Self {
        if status == 401 {
            return Self::Unauthorized;
        }
        if status == 410 {
            return Self::CursorExpired;
        }
        match serde_json::from_slice::<ErrorResponse>(body) {
            Ok(error) => {
                let message = match &error.current_tier {
                    Some(tier) => format!("{} (current tier: {tier})", error.message),
                    None => error.message,
                };
                Self::Http {
                    status,
                    code: error.error,
                    message,
                    hint: error.hint.map(String::into_boxed_str),
                    field: error.field.map(String::into_boxed_str),
                    param: error.param.map(String::into_boxed_str),
                    current_tier: error.current_tier.map(String::into_boxed_str),
                }
            }
            Err(_) => Self::Http {
                status,
                code: status_code(status).to_string(),
                message: format!("Hub returned HTTP {status}"),
                hint: None,
                field: None,
                param: None,
                current_tier: None,
            },
        }
    }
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
        410 => "CursorExpired",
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
        let ClientError::Http {
            message,
            current_tier,
            ..
        } = &error
        else {
            panic!("expected an HTTP error");
        };
        assert_eq!(current_tier.as_deref(), Some("worker"));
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
        let ClientError::Http {
            hint, field, param, ..
        } = &error
        else {
            panic!("expected an HTTP error");
        };
        assert_eq!(hint.as_deref(), Some("use 1..=2000"));
        assert_eq!(field.as_deref(), Some("limit"));
        assert_eq!(param.as_deref(), Some("limit"));
    }
}
