//! Optional latest-value Markdown Task result, owned by the claiming Worker.
//!
//! The Harness writes one local Markdown file; the Worker reconciles the Hub copy with
//! its current content. There is no artifact, attachment, history, or Result verifier
//! model (`harness-integration.md`), and no revision counter: the Hub keeps one latest
//! value per Task plus the SHA-256 of that value.

use crate::id::TaskId;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

/// Maximum accepted result text length in bytes (64 KiB).
pub const MAX_RESULT_BYTES: usize = 64 * 1024;

/// Lowercase hexadecimal encoding of arbitrary bytes.
pub fn hex_lower(bytes: impl AsRef<[u8]>) -> String {
    let bytes = bytes.as_ref();
    let mut hex = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        use std::fmt::Write;
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Lowercase hex SHA-256 of the exact bytes.
pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_lower(Sha256::digest(bytes))
}

/// Lowercase hex SHA-256 of the exact UTF-8 result bytes.
///
/// The digest covers the Markdown text only; links inside it are text, and there is no
/// separate reference or attachment model to hash.
pub fn result_sha256(text: &str) -> String {
    sha256_hex(text.as_bytes())
}

/// Worker HTTP result reconciliation for one Task.
///
/// `text: Some(Some(..))` replaces the Hub copy. `text: Some(None)` states that, after local
/// recovery, there is no Result at all, and clears any stored copy. An **omitted** `text`
/// is a malformed report, not a clear: it is rejected so a truncated request cannot erase
/// the stored value. `observedAtMs` orders writes so a delayed one can never undo a newer
/// value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResultReportRequest {
    pub observed_at_ms: i64,
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub text: Option<Option<String>>,
}

/// A present field (even `null`) deserializes to `Some(..)`, so omitted and explicit `null`
/// remain distinguishable.
fn present<'de, D, T>(deserializer: D) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

impl ResultReportRequest {
    /// Validate bounds that do not depend on stored Task state.
    pub fn validate(&self) -> Result<(), ResultValidationError> {
        let Some(text) = &self.text else {
            return Err(ResultValidationError::MissingText);
        };
        if let Some(text) = text {
            if text.len() > MAX_RESULT_BYTES {
                return Err(ResultValidationError::TooLarge);
            }
            if text.trim().is_empty() {
                return Err(ResultValidationError::Empty);
            }
        }
        Ok(())
    }

    /// Digest the value this report asks the Hub to hold, if any.
    pub fn digest(&self) -> Option<String> {
        self.text.as_ref()?.as_deref().map(result_sha256)
    }
}

/// Acknowledgement of one reconciled result value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultReceipt {
    pub task_id: TaskId,
    /// When the Hub last stored a value; `None` means the Task currently has no Result.
    pub recorded_at_ms: Option<i64>,
    /// SHA-256 of the stored value, so a client can compare without re-reading the text.
    pub result_sha256: Option<String>,
    /// This report removed a previously stored value.
    pub cleared: bool,
    /// The Hub already held exactly this value; nothing was written.
    pub duplicate: bool,
}

/// `GET /v1/worker/tasks/{taskId}/result` response for the Task's own Worker, so
/// `myrlet result status` can compare the local copy with the Hub copy without writing.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkerResultView {
    pub task_id: TaskId,
    pub text: Option<String>,
    pub recorded_at_ms: Option<i64>,
    pub result_sha256: Option<String>,
}

#[derive(Debug, Error)]
pub enum ResultValidationError {
    #[error("result text is required; send null to clear the stored result")]
    MissingText,
    #[error("result exceeds the maximum size")]
    TooLarge,
    #[error("result is empty")]
    Empty,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(observed_at_ms: i64, text: Option<&str>) -> ResultReportRequest {
        ResultReportRequest {
            observed_at_ms,
            text: Some(text.map(str::to_owned)),
        }
    }

    #[test]
    fn omitted_text_is_rejected_while_explicit_null_clears() {
        let omitted: ResultReportRequest = serde_json::from_str(r#"{"observedAtMs":7}"#).unwrap();
        assert_eq!(omitted.text, None);
        assert!(matches!(
            omitted.validate(),
            Err(ResultValidationError::MissingText)
        ));
        assert_eq!(omitted.digest(), None);

        let explicit: ResultReportRequest =
            serde_json::from_str(r#"{"observedAtMs":7,"text":null}"#).unwrap();
        assert_eq!(explicit.text, Some(None));
        assert!(explicit.validate().is_ok());
        assert_eq!(explicit.digest(), None);

        let value: ResultReportRequest =
            serde_json::from_str(r#"{"observedAtMs":7,"text":"x"}"#).unwrap();
        assert_eq!(value.text, Some(Some("x".to_owned())));
        assert!(value.validate().is_ok());
    }

    #[test]
    fn request_rejects_empty_and_oversized_text() {
        assert!(matches!(
            request(1, Some("  \n")).validate(),
            Err(ResultValidationError::Empty)
        ));
        assert!(matches!(
            request(1, Some(&"x".repeat(MAX_RESULT_BYTES + 1))).validate(),
            Err(ResultValidationError::TooLarge)
        ));
        assert!(request(7, None).validate().is_ok());
    }

    #[test]
    fn clearing_and_content_share_one_wire_shape_with_observed_at() {
        assert_eq!(
            serde_json::to_value(request(7, Some("text"))).unwrap(),
            serde_json::json!({ "observedAtMs": 7, "text": "text" })
        );
        assert_eq!(
            serde_json::to_value(request(7, None)).unwrap(),
            serde_json::json!({ "observedAtMs": 7, "text": null })
        );
        assert_eq!(request(7, None).digest(), None);
        assert!(serde_json::from_str::<ResultReportRequest>(
            r#"{"epoch":7,"observedAtMs":7,"text":"x"}"#
        )
        .is_err());
    }

    #[test]
    fn digest_is_stable_hex_sha256_of_the_text() {
        assert_eq!(request(1, Some("")).digest(), request(1, Some("")).digest());
        let hex = result_sha256("# Findings\n");
        assert_eq!(hex.len(), 64);
        assert!(hex.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_ne!(hex, result_sha256("# Findings\n\n- one"));
    }

    #[test]
    fn sha256_hex_matches_a_known_lowercase_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(result_sha256("abc"), sha256_hex(b"abc"));
    }

    #[test]
    fn receipt_and_view_name_the_task() {
        let receipt = ResultReceipt {
            task_id: TaskId::new("task_1"),
            recorded_at_ms: Some(5),
            result_sha256: Some(result_sha256("x")),
            cleared: false,
            duplicate: true,
        };
        let value = serde_json::to_value(&receipt).unwrap();
        assert_eq!(value["taskId"], "task_1");
        assert_eq!(value["recordedAtMs"], 5);
        assert_eq!(value["duplicate"], true);
        let view = WorkerResultView {
            task_id: TaskId::new("task_1"),
            text: None,
            recorded_at_ms: None,
            result_sha256: None,
        };
        assert_eq!(
            serde_json::to_value(&view).unwrap(),
            serde_json::json!({
                "taskId": "task_1", "text": null,
                "recordedAtMs": null, "resultSha256": null
            })
        );
    }
}
