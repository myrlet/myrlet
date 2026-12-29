//! Worker reporting failures and the claim-reply conflict classification.

use protocol::{
    ErrorResponse, LifecycleValidationError, ProgressValidationError, ResultValidationError,
};

/// One Hub error response rendered with its stable code and offending field when present.
fn response_message(status: u16, code: Option<&str>, field: Option<&str>, message: &str) -> String {
    let mut text = match code {
        Some(code) => format!("Hub responded with status {status} ({code}): {message}"),
        None => format!("Hub responded with status {status}: {message}"),
    };
    if let Some(field) = field {
        text.push_str(&format!("\nfield: {field}"));
    }
    text
}

/// Stable Hub code for a claim whose complete Context exceeds the budget.
const CONTEXT_TOO_LARGE: &str = "ContextSnapshotTooLarge";

/// Stable Hub code for a claim targeting a Slot that already holds an active claim.
const SLOT_OCCUPIED: &str = "SlotOccupied";

/// Progress/Lifecycle/Result/Activity reporting failures.
#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("task {0} write was rejected for a superseded connection")]
    StaleWrite(String),
    #[error("Hub rejected the Worker credential")]
    Unauthorized,
    /// The request could not be sent or its response body could not be read.
    #[error("Hub request failed: {0}")]
    Transport(String),
    /// The Hub answered successfully, but the reply body was not the expected shape.
    /// Retrying the same request cannot fix a malformed body, and the connection is fine.
    #[error("Hub reply could not be decoded: {0}")]
    Decode(String),
    #[error("{}", response_message(*status, code.as_deref(), field.as_deref(), message))]
    Response {
        status: u16,
        /// Stable `error` code from the Hub error body, when parseable.
        code: Option<String>,
        /// Structured offending body field from the Hub error body, when present.
        field: Option<String>,
        message: String,
    },
    #[error(transparent)]
    InvalidProgress(#[from] ProgressValidationError),
    #[error(transparent)]
    InvalidLifecycle(#[from] LifecycleValidationError),
    #[error(transparent)]
    InvalidResult(#[from] ResultValidationError),
}

impl ReportError {
    /// Decode one non-success Hub response into the stable Worker reporting error.
    ///
    /// `409 StaleWrite` fences a superseded connection; `401`/`403` is an authentication
    /// refusal. Every other response preserves the stable Hub code, offending field, and
    /// message when the body decodes, and falls back to the HTTP status when it does not.
    pub(super) fn from_hub_response(task_id: &str, status: u16, body: &[u8]) -> Self {
        let parsed = serde_json::from_slice::<ErrorResponse>(body).ok();
        if status == 409
            && parsed
                .as_ref()
                .is_some_and(|error| error.error == "StaleWrite")
        {
            return Self::StaleWrite(task_id.to_owned());
        }
        if matches!(status, 401 | 403) {
            return Self::Unauthorized;
        }
        match parsed {
            Some(error) => Self::Response {
                status,
                code: Some(error.error),
                field: error.field,
                message: error.message,
            },
            None => Self::Response {
                status,
                code: None,
                field: None,
                message: format!("Hub returned HTTP {status}"),
            },
        }
    }

    /// The Hub refused a claim because the Task's complete Context exceeds the budget.
    pub fn is_context_too_large(&self) -> bool {
        matches!(self, Self::Response { code: Some(code), .. } if code == CONTEXT_TOO_LARGE)
    }

    /// The Hub refused a claim because this Slot already holds an active claim.
    pub fn is_slot_occupied(&self) -> bool {
        matches!(self, Self::Response { code: Some(code), .. } if code == SLOT_OCCUPIED)
    }

    /// Whether the caller can retry this report later.
    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Response { status, .. } => {
                *status >= 500 || http_transport::is_retryable_status(*status)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ReportError;

    #[test]
    fn hub_responses_keep_claim_conflict_codes_and_messages() {
        let body = br#"{"error":"ContextSnapshotTooLarge","message":"the resolved context snapshot is 200000 bytes, exceeding the 196608 byte limit"}"#;
        let error = ReportError::from_hub_response("BXEGG8W34WTZTRM8", 409, body);
        assert!(error.is_context_too_large());
        assert!(!error.is_retryable());
        let text = error.to_string();
        assert!(text.contains("200000") && text.contains("196608"), "{text}");

        let occupied = ReportError::Response {
            status: 409,
            code: Some("SlotOccupied".to_owned()),
            field: None,
            message: "the Slot already holds an active claim".to_owned(),
        };
        assert!(occupied.is_slot_occupied());
        assert!(!occupied.is_context_too_large());
        assert!(!occupied.is_retryable());

        for code in ["AlreadyClaimed", "InvalidTransition"] {
            let body = format!(r#"{{"error":"{code}","message":"m"}}"#);
            let error = ReportError::from_hub_response("BXEGG8W34WTZTRM8", 409, body.as_bytes());
            assert!(
                matches!(
                    &error,
                    ReportError::Response {
                        status: 409,
                        code: Some(parsed),
                        ..
                    } if parsed == code
                ),
                "{code} stays an ordinary claim conflict: {error:?}"
            );
        }
        assert!(matches!(
            ReportError::from_hub_response("BXEGG8W34WTZTRM8", 409, b"not json"),
            ReportError::Response {
                status: 409,
                code: None,
                ..
            }
        ));
        assert!(matches!(
            ReportError::from_hub_response(
                "BXEGG8W34WTZTRM8",
                409,
                br#"{"error":"StaleWrite","message":"m"}"#
            ),
            ReportError::StaleWrite(task) if task == "BXEGG8W34WTZTRM8"
        ));
        assert!(matches!(
            ReportError::from_hub_response("BXEGG8W34WTZTRM8", 401, b""),
            ReportError::Unauthorized
        ));
        assert!(matches!(
            ReportError::from_hub_response("BXEGG8W34WTZTRM8", 403, b""),
            ReportError::Unauthorized
        ));
    }

    #[test]
    fn hub_response_errors_keep_the_code_and_field_in_their_message() {
        let with_detail = ReportError::Response {
            status: 400,
            code: Some("InvalidInput".to_owned()),
            field: Some("sourceRoundNumber".to_owned()),
            message: "must be positive".to_owned(),
        };
        assert_eq!(
            with_detail.to_string(),
            "Hub responded with status 400 (InvalidInput): must be positive\nfield: sourceRoundNumber"
        );
        let plain = ReportError::Response {
            status: 503,
            code: None,
            field: None,
            message: "Hub returned HTTP 503".to_owned(),
        };
        assert_eq!(
            plain.to_string(),
            "Hub responded with status 503: Hub returned HTTP 503"
        );
    }

    #[test]
    fn retry_classification_for_hub_outcomes_is_unchanged() {
        assert!(ReportError::Transport("connection reset".into()).is_retryable());
        assert!(ReportError::Response {
            status: 500,
            code: None,
            field: None,
            message: String::new(),
        }
        .is_retryable());
        for status in [408, 429, 502, 503, 504] {
            assert!(ReportError::Response {
                status,
                code: None,
                field: None,
                message: String::new(),
            }
            .is_retryable());
        }
        assert!(!ReportError::Response {
            status: 400,
            code: None,
            field: None,
            message: String::new(),
        }
        .is_retryable());
        assert!(!ReportError::Decode("bad body".into()).is_retryable());
        assert!(!ReportError::Unauthorized.is_retryable());
        assert!(!ReportError::StaleWrite("BXEGG8W34WTZTRM8".into()).is_retryable());
    }

    #[test]
    fn retry_classification_covers_terminal_and_transient_hub_statuses() {
        let response = |status| ReportError::Response {
            status,
            code: None,
            field: None,
            message: String::new(),
        };
        for status in (500..=599).chain([408, 429]) {
            assert!(response(status).is_retryable(), "status {status}");
        }
        for status in [400, 401, 403, 404, 405, 409, 410, 413, 422, 499] {
            assert!(!response(status).is_retryable(), "status {status}");
        }
    }

    #[test]
    fn hub_response_mapping_preserves_terminal_and_malformed_outcomes() {
        let not_found = ReportError::from_hub_response(
            "BXEGG8W34WTZTRM8",
            404,
            br#"{"error":"NotFound","message":"missing","field":"taskId"}"#,
        );
        assert!(matches!(
            &not_found,
            ReportError::Response {
                status: 404,
                code: Some(code),
                field: Some(field),
                ..
            } if code == "NotFound" && field == "taskId"
        ));
        assert!(!not_found.is_retryable());

        let unavailable = ReportError::from_hub_response("BXEGG8W34WTZTRM8", 503, b"gateway down");
        assert!(matches!(
            &unavailable,
            ReportError::Response {
                status: 503,
                code: None,
                field: None,
                ..
            }
        ));
        assert!(unavailable.is_retryable());
        assert!(unavailable.to_string().contains("Hub returned HTTP 503"));
    }
}
