//! Bounded reads for CLI file and standard-input payloads.

use std::fs::File;
use std::io::{self, BufRead, Read};

use crate::CliError;

/// Read at most `limit` bytes, taking one extra byte to detect an oversized input
/// before UTF-8 or payload parsing.
pub(crate) fn read_bounded_bytes<R: Read>(
    reader: R,
    limit: usize,
    description: &str,
) -> Result<Vec<u8>, CliError> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| CliError::Runtime(format!("failed to read {description}: {error}")))?;
    if bytes.len() > limit {
        return Err(CliError::Runtime(format!(
            "{description} exceeds the {limit}-byte limit"
        )));
    }
    Ok(bytes)
}

pub(crate) fn read_bounded_text<R: Read>(
    reader: R,
    limit: usize,
    description: &str,
) -> Result<String, CliError> {
    let bytes = read_bounded_bytes(reader, limit, description)?;
    String::from_utf8(bytes).map_err(|error| {
        CliError::Runtime(format!(
            "failed to decode {description}: invalid UTF-8: {error}"
        ))
    })
}

pub(crate) fn read_bounded_line<R: BufRead>(
    reader: R,
    limit: usize,
    description: &str,
) -> Result<String, CliError> {
    let mut bytes = Vec::new();
    reader
        .take(limit as u64 + 1)
        .read_until(b'\n', &mut bytes)
        .map_err(|error| CliError::Runtime(format!("failed to read {description}: {error}")))?;
    if bytes.last() == Some(&b'\n') {
        bytes.pop();
        if bytes.last() == Some(&b'\r') {
            bytes.pop();
        }
    } else if bytes.len() > limit && bytes.last() == Some(&b'\r') {
        bytes.pop();
    }
    if bytes.len() > limit {
        return Err(CliError::Runtime(format!(
            "{description} exceeds the {limit}-byte limit"
        )));
    }
    String::from_utf8(bytes).map_err(|error| {
        CliError::Runtime(format!(
            "failed to decode {description}: invalid UTF-8: {error}"
        ))
    })
}

pub(crate) fn read_file_text(
    path: &str,
    limit: usize,
    description: &str,
) -> Result<String, CliError> {
    let file = File::open(path)
        .map_err(|error| CliError::Runtime(format!("{description} could not be read: {error}")))?;
    read_bounded_text(file, limit, description)
}

pub(crate) fn read_stdin_text(limit: usize, description: &str) -> Result<String, CliError> {
    read_bounded_text(io::stdin().lock(), limit, description)
}

pub(crate) fn read_stdin_line(limit: usize, description: &str) -> Result<String, CliError> {
    read_bounded_line(io::stdin().lock(), limit, description)
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::{read_bounded_line, read_bounded_text};
    use crate::CliError;

    fn message(error: CliError) -> String {
        match error {
            CliError::Runtime(message) | CliError::Usage(message) => message,
            CliError::Timeout => "timeout".to_string(),
        }
    }

    #[test]
    fn bounded_reads_accept_the_exact_limit_and_reject_one_extra_byte_before_utf8() {
        let accepted =
            read_bounded_text(Cursor::new(vec![b'a'; 8]), 8, "test input").expect("exact limit");
        assert_eq!(accepted, "aaaaaaaa");

        let mut reader = Cursor::new(vec![0xff; 32]);
        let error = read_bounded_text(&mut reader, 8, "test input").expect_err("oversized input");
        let error = message(error);
        assert!(error.contains("exceeds the 8-byte limit"), "{error}");
        assert_eq!(
            reader.position(),
            9,
            "the reader stops after limit + 1 bytes"
        );
        assert!(
            !error.to_ascii_lowercase().contains("utf-8"),
            "the byte cap must run before UTF-8 decoding: {error}"
        );
    }

    #[test]
    fn bounded_line_reads_stop_at_limit_plus_one_and_trim_the_line_ending() {
        let mut reader = Cursor::new(vec![b'x'; 32]);
        let error = read_bounded_line(&mut reader, 8, "test line").expect_err("oversized line");
        let error = message(error);
        assert!(error.contains("exceeds the 8-byte limit"), "{error}");
        assert_eq!(
            reader.position(),
            9,
            "the reader stops after limit + 1 bytes"
        );

        let accepted = read_bounded_line(Cursor::new(b"12345678\r\n"), 8, "test line")
            .expect("line ending after the limit is accepted");
        assert_eq!(accepted, "12345678");
    }
}
