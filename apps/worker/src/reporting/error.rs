//! Worker reporting failures and the claim-reply conflict classification.

use protocol::{ClaimTaskResponse, ErrorResponse, ProgressValidationError, ResultValidationError};

/// Classify a `409` claim reply by its stable Hub error code.
///
/// `StaleWrite` fences a superseded connection. `ContextSnapshotTooLarge` is a definite
/// refusal that committed nothing but is not a lost race: it keeps the code and the Hub's
/// size/limit message so the Worker can report it. Every other conflict
/// (`AlreadyClaimed`, `InvalidTransition`, ...) means another claim or state change won.
pub(super) fn claim_conflict(
    task_id: &str,
    body: &[u8],
) -> Result<Option<ClaimTaskResponse>, ReportError> {
    let parsed = serde_json::from_slice::<ErrorResponse>(body).ok();
    match parsed {
        Some(error) if error.error == "StaleWrite" => {
            Err(ReportError::StaleWrite(task_id.to_owned()))
        }
        Some(error) if error.error == CONTEXT_TOO_LARGE => Err(ReportError::Response {
            status: 409,
            code: Some(error.error),
            message: error.message,
        }),
        _ => Ok(None),
    }
}

/// Stable Hub code for a claim whose complete Context exceeds the budget.
const CONTEXT_TOO_LARGE: &str = "ContextSnapshotTooLarge";

/// Progress/Finish/Result/Activity reporting failures.
#[derive(Debug, thiserror::Error)]
pub enum ReportError {
    #[error("task {0} write was rejected for a superseded connection")]
    StaleWrite(String),
    #[error("Hub rejected the Worker credential")]
    Unauthorized,
    #[error("task id {0:?} is not a canonical task identifier")]
    InvalidTaskId(String),
    /// No live Hub session; nothing was sent and the local intent stays pending.
    #[error("no live Hub connection")]
    NoConnection,
    /// The local store no longer records the Task, so there is no path or state to write.
    #[error("task {0} has no local Task record")]
    NoLocalTask(String),
    /// The persisted Result observation stamp is already `i64::MAX`; no newer stamp exists.
    #[error("task {0} Result observation stamp is exhausted")]
    ResultStampExhausted(String),
    /// The local Result file could not be read completely; nothing was sent.
    #[error("local Result for task {0} could not be read: {1}")]
    LocalRead(String, String),
    /// The local Task record could not be saved, so nothing was sent. Not a Hub failure.
    #[error("local Task record could not be saved: {0}")]
    Local(String),
    /// The request could not be sent or its response body could not be read.
    #[error("Hub request failed: {0}")]
    Transport(String),
    /// The Hub answered successfully, but the reply body was not the expected shape.
    /// Retrying the same request cannot fix a malformed body, and the connection is fine.
    #[error("Hub reply could not be decoded: {0}")]
    Decode(String),
    #[error("Hub responded with status {status}: {message}")]
    Response {
        status: u16,
        /// Stable `error` code from the Hub error body, when parseable.
        code: Option<String>,
        message: String,
    },
    #[error(transparent)]
    InvalidProgress(#[from] ProgressValidationError),
    #[error(transparent)]
    InvalidResult(#[from] ResultValidationError),
}

impl ReportError {
    /// Whether retrying later can plausibly succeed (the Task stays pending).
    /// The Hub refused a claim because the Task's complete Context exceeds the budget.
    pub(crate) fn is_context_too_large(&self) -> bool {
        matches!(self, Self::Response { code: Some(code), .. } if code == CONTEXT_TOO_LARGE)
    }

    pub fn is_retryable(&self) -> bool {
        match self {
            Self::Transport(_) => true,
            Self::Response { status, .. } => *status >= 500 || *status == 429,
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{claim_conflict, ReportError};

    #[test]
    fn claim_conflicts_keep_the_oversized_context_code_and_message() {
        let body = br#"{"error":"ContextSnapshotTooLarge","message":"the resolved context snapshot is 200000 bytes, exceeding the 196608 byte limit"}"#;
        let error = claim_conflict("BXEGG8W34WTZTRM8", body)
            .expect_err("an oversized Context is not a lost race");
        assert!(error.is_context_too_large());
        assert!(!error.is_retryable());
        let text = error.to_string();
        assert!(text.contains("200000") && text.contains("196608"), "{text}");

        for code in ["AlreadyClaimed", "InvalidTransition"] {
            let body = format!(r#"{{"error":"{code}","message":"m"}}"#);
            assert!(
                matches!(
                    claim_conflict("BXEGG8W34WTZTRM8", body.as_bytes()),
                    Ok(None)
                ),
                "{code} stays an ordinary claim conflict"
            );
        }
        assert!(matches!(
            claim_conflict("BXEGG8W34WTZTRM8", b"not json"),
            Ok(None)
        ));
        assert!(matches!(
            claim_conflict("BXEGG8W34WTZTRM8", br#"{"error":"StaleWrite","message":"m"}"#),
            Err(ReportError::StaleWrite(task)) if task == "BXEGG8W34WTZTRM8"
        ));
    }

    #[test]
    fn local_preconditions_are_named_without_claiming_a_save_failure() {
        let cases = [
            (ReportError::NoConnection, "no live Hub connection"),
            (
                ReportError::NoLocalTask("BXEGG8W34WTZTRM8".into()),
                "task BXEGG8W34WTZTRM8 has no local Task record",
            ),
            (
                ReportError::ResultStampExhausted("BXEGG8W34WTZTRM8".into()),
                "task BXEGG8W34WTZTRM8 Result observation stamp is exhausted",
            ),
            (
                ReportError::LocalRead("BXEGG8W34WTZTRM8".into(), "file is incomplete".into()),
                "local Result for task BXEGG8W34WTZTRM8 could not be read: file is incomplete",
            ),
            (
                ReportError::Local("disk full".into()),
                "local Task record could not be saved: disk full",
            ),
        ];
        for (error, expected) in cases {
            let message = error.to_string();
            assert!(
                message.contains(expected),
                "{message:?} did not contain {expected:?}"
            );
            assert!(
                !error.is_retryable(),
                "a local precondition failure must not be retried: {message}"
            );
            if !matches!(&error, ReportError::Local(_)) {
                assert!(
                    !message.contains("local Task record could not be saved"),
                    "only an actual save failure may claim one: {message}"
                );
            }
        }
    }

    #[test]
    fn retry_classification_for_hub_outcomes_is_unchanged() {
        assert!(ReportError::Transport("connection reset".into()).is_retryable());
        assert!(ReportError::Response {
            status: 500,
            code: None,
            message: String::new(),
        }
        .is_retryable());
        assert!(ReportError::Response {
            status: 429,
            code: None,
            message: String::new(),
        }
        .is_retryable());
        assert!(!ReportError::Response {
            status: 400,
            code: None,
            message: String::new(),
        }
        .is_retryable());
        assert!(!ReportError::Decode("bad body".into()).is_retryable());
        assert!(!ReportError::Unauthorized.is_retryable());
        assert!(!ReportError::StaleWrite("BXEGG8W34WTZTRM8".into()).is_retryable());
        assert!(!ReportError::InvalidTaskId("../task_1".into()).is_retryable());
    }
}
