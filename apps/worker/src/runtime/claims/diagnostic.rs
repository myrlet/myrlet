//! Bounded, UTF-8-safe start-failure diagnostics built from the Harness stderr head.

use std::io::Read;

use execution::LocalTaskRecord;

/// Build a bounded readable failure diagnostic from the Harness stderr head and a local
/// observation. Stderr is primary; the local message is appended when room remains.
pub(crate) fn failure_diagnostic(record: &LocalTaskRecord, message: Option<&str>) -> String {
    let stderr = stderr_head(record).unwrap_or_default();
    let message = message.unwrap_or("").trim();
    let mut diagnostic = String::new();
    if !stderr.is_empty() {
        diagnostic.push_str(&stderr);
        if !message.is_empty() {
            diagnostic.push_str("\n\n");
            diagnostic.push_str(message);
        }
    } else if !message.is_empty() {
        diagnostic.push_str(message);
    } else {
        diagnostic.push_str("the Harness exited abnormally before Round 1 started");
    }
    bounded_head(&diagnostic, protocol::MAX_FAILURE_DIAGNOSTIC_BYTES)
}

/// Read at most the first bounded stderr bytes from the private Task directory.
fn stderr_head(record: &LocalTaskRecord) -> Option<String> {
    let file = protocol::open_private_read(&record.stderr_path()).ok()?;
    let mut bytes = Vec::new();
    file.take(protocol::MAX_FAILURE_DIAGNOSTIC_BYTES as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Keep the leading UTF-8-safe bytes up to `limit`.
pub(crate) fn bounded_head(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{ExecutorKind, SlotId, TaskId};

    fn record_with_stderr(bytes: &[u8]) -> (tempfile::TempDir, LocalTaskRecord) {
        let directory = tempfile::tempdir().expect("temp dir");
        let task_dir = directory.path().join("task");
        protocol::ensure_private_dir(&task_dir).expect("private task dir");
        let record = LocalTaskRecord::new(
            TaskId::parse("R1DX502S605EFK24").expect("task id"),
            SlotId::new("slot-1"),
            ExecutorKind::Process,
            task_dir,
        );
        protocol::write_private_file_atomic(&record.stderr_path(), bytes).expect("stderr");
        (directory, record)
    }

    #[test]
    fn failure_diagnostic_is_valid_utf8_when_truncation_splits_a_character() {
        let mut bytes = vec![b'a'; protocol::MAX_FAILURE_DIAGNOSTIC_BYTES - 1];
        bytes.extend_from_slice("é".as_bytes());
        bytes.extend_from_slice(b"tail");
        let (_directory, record) = record_with_stderr(&bytes);

        let diagnostic = failure_diagnostic(&record, Some("message"));
        assert!(diagnostic.len() <= protocol::MAX_FAILURE_DIAGNOSTIC_BYTES);
        assert!(std::str::from_utf8(diagnostic.as_bytes()).is_ok());
        assert!(diagnostic.starts_with('a'));
    }

    #[test]
    fn failure_diagnostic_is_valid_utf8_and_bounded_for_invalid_stderr_bytes() {
        let bytes = vec![0xff; protocol::MAX_FAILURE_DIAGNOSTIC_BYTES];
        let (_directory, record) = record_with_stderr(&bytes);

        let diagnostic = failure_diagnostic(&record, Some("message"));
        assert!(diagnostic.len() <= protocol::MAX_FAILURE_DIAGNOSTIC_BYTES);
        assert!(std::str::from_utf8(diagnostic.as_bytes()).is_ok());
        assert!(diagnostic.contains('\u{fffd}'));
    }
}
