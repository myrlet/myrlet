//! Shared canonical ID parsing and idempotency-key generation.

use crate::CliError;

pub(crate) fn new_key() -> String {
    format!("myrlet-{}", uuid::Uuid::new_v4().simple())
}

/// Parse one canonical Task ID at a CLI command boundary before any Hub call.
pub(crate) fn parse_task_id(raw: &str) -> Result<protocol::TaskId, CliError> {
    protocol::TaskId::new(raw).map_err(|_| {
        CliError::Usage(format!(
            "a Task ID must be 16 Crockford Base32 characters, got {raw:?}"
        ))
    })
}

/// Parse one canonical Worker ID at a CLI command boundary before any Hub call.
pub(crate) fn parse_worker_id(raw: &str) -> Result<protocol::WorkerId, CliError> {
    protocol::WorkerId::new(raw).map_err(|_| {
        CliError::Usage(format!(
            "a Worker ID must be 16 Crockford Base32 characters, got {raw:?}"
        ))
    })
}

/// Parse one canonical Schedule ID at a CLI command boundary before any Hub call.
pub(crate) fn parse_schedule_id(raw: &str) -> Result<protocol::ScheduleId, CliError> {
    protocol::ScheduleId::new(raw).map_err(|_| {
        CliError::Usage(format!(
            "a Schedule ID must be 16 Crockford Base32 characters, got {raw:?}"
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn malformed_ids_are_usage_errors_and_canonical_ids_parse() {
        for error in [
            parse_task_id("bad").err(),
            parse_worker_id("bad").err(),
            parse_schedule_id("bad").err(),
        ] {
            let Some(CliError::Usage(message)) = error else {
                panic!("a malformed ID must be a usage error");
            };
            assert!(
                message.contains("16 Crockford Base32 characters"),
                "{message}"
            );
        }
        assert!(parse_task_id("R1DX502S605EFK24").is_ok());
        assert!(parse_worker_id("RDGS551FDJJSMWXS").is_ok());
        assert!(parse_schedule_id("R1DX502S605EFK24").is_ok());
    }

    #[test]
    fn generated_idempotency_keys_are_unique_cli_keys() {
        let first = new_key();
        let second = new_key();
        assert!(first.starts_with("myrlet-"), "{first}");
        assert_ne!(first, second);
    }
}
