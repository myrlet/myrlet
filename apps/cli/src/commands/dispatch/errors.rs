//! Hub client error mapping shared by every command domain.

use client::ClientError;

use crate::CliError;

/// Map a client failure onto a runtime CLI error.
pub(crate) fn runtime(error: ClientError) -> CliError {
    CliError::Runtime(client_error_message(&error))
}

/// Render one client failure, appending the Hub's structured remediation fields.
pub(crate) fn client_error_message(error: &ClientError) -> String {
    match error {
        ClientError::Unauthorized(Some(detail)) => {
            let mut message = format!("Hub rejected the bearer credential: {}", detail.message);
            if let Some(hint) = &detail.hint {
                message.push_str(&format!(
                    "\nhint: {}",
                    crate::output::sanitize_terminal(hint)
                ));
            }
            message
        }
        ClientError::Http { .. } => {
            let mut message = error.to_string();
            if let Some(detail) = error.http_detail() {
                for (label, value) in [
                    ("hint", &detail.hint),
                    ("field", &detail.field),
                    ("param", &detail.param),
                    ("requestId", &detail.request_id),
                ] {
                    if let Some(value) = value {
                        message.push_str(&format!(
                            "\n{label}: {}",
                            crate::output::sanitize_terminal(value)
                        ));
                    }
                }
            }
            message
        }
        other => other.to_string(),
    }
}

/// Map a submit/retry/import failure whose outcome may be unknown.
///
/// Re-running such a request can create a duplicate Task, so the exact key used is always
/// reported for the operator to retry with. Ambiguous outcomes are transport failures, an
/// undecodable success response, request timeouts, rate limits, and server-side failures; a
/// definitive rejection (4xx) needs no hint. No automatic retry happens here.
pub(crate) fn runtime_idempotent(error: ClientError, key: &str) -> CliError {
    if error_may_have_committed(&error) {
        CliError::Runtime(format!(
            "{}\nthe outcome is uncertain; retry with --idempotency-key {key}",
            client_error_message(&error)
        ))
    } else {
        CliError::Runtime(client_error_message(&error))
    }
}

fn error_may_have_committed(error: &ClientError) -> bool {
    match error {
        ClientError::Transport(_) | ClientError::Decode(_) => true,
        ClientError::Http { status, .. } => matches!(*status, 408 | 429) || *status >= 500,
        ClientError::InvalidUrl(_)
        | ClientError::InvalidArgument(_)
        | ClientError::Unauthorized(_)
        | ClientError::Write(_)
        | ClientError::StreamOverflow => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(error: ClientError) -> String {
        match runtime_idempotent(error, "fixed-key-1") {
            CliError::Runtime(message) => message,
            CliError::Usage(message) => panic!("unexpected usage error: {message}"),
            CliError::Timeout => panic!("unexpected timeout"),
        }
    }

    #[test]
    fn only_ambiguous_outcomes_keep_the_idempotency_key_hint() {
        fn http(status: u16, code: &str, message: &str) -> ClientError {
            ClientError::Http {
                status,
                code: code.to_string(),
                message: message.to_string(),
                detail: None,
            }
        }

        let ambiguous = [
            ClientError::Transport("connection reset".to_string()),
            ClientError::Decode("bad response body".to_string()),
            http(408, "RequestTimeout", "timed out"),
            http(429, "TooManyRequests", "slow down"),
            http(503, "Unavailable", "draining"),
        ];
        for error in ambiguous {
            let message = message(error);
            assert!(
                message.contains("retry with --idempotency-key fixed-key-1"),
                "{message}"
            );
        }

        for status in [400, 403, 404, 409, 413] {
            let message = message(http(status, "Rejected", "rejected"));
            assert!(!message.contains("--idempotency-key"), "{message}");
        }
    }

    #[test]
    fn a_structured_http_error_appends_its_remediation_and_request_id() {
        let error = ClientError::Http {
            status: 400,
            code: "InvalidInput".to_string(),
            message: "the reason is too long".to_string(),
            detail: Some(Box::new(client::HttpDetail {
                hint: Some("keep it under 2000 characters".into()),
                field: Some("reason".into()),
                param: Some("reason".into()),
                request_id: Some("req_9".into()),
                current_tier: None,
            })),
        };
        let rendered = client_error_message(&error);
        assert!(
            rendered.contains("hint: keep it under 2000 characters"),
            "{rendered}"
        );
        assert!(rendered.contains("field: reason"), "{rendered}");
        assert!(rendered.contains("param: reason"), "{rendered}");
        assert!(rendered.contains("requestId: req_9"), "{rendered}");
    }
}
