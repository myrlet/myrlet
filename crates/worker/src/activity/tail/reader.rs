//! Bounded raw file reads for Activity stream tailing and process output.

use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use protocol::MAX_OUTPUT_TEXT_BYTES;

/// Maximum bytes one poll may read, so a large or continuously growing file never turns a
/// single reconciliation tick into an unbounded read.
pub(super) const POLL_READ_LIMIT: u64 = 4 * 1024 * 1024;

#[derive(Debug, Default)]
pub(super) struct ReadChunk {
    pub(super) text: Option<String>,
    /// Raw byte length of each complete line in `text`, including its trailing newline.
    pub(super) line_lengths: Vec<u64>,
    /// Byte offset the chunk's first line starts at.
    pub(super) base: u64,
    pub(super) more: bool,
    /// Byte offset just past an oversized record's newline, when one was scanned.
    pub(super) oversized_end: Option<u64>,
}

/// Read at most one chunk, advancing the candidate offset only past complete lines.
/// If a raw line exceeds the chunk, scan it incrementally without buffering it. Keep the
/// checkpoint at the start of that line until its newline is found, so a restart can
/// reproduce the omission and sequence number. `end` bounds the read: no byte at or past it is
/// consumed.
pub(super) fn read_new_lines(
    path: &Path,
    offset: &mut u64,
    oversized_scan: &mut Option<u64>,
    end: u64,
) -> std::io::Result<ReadChunk> {
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && *offset == 0
                && oversized_scan.is_none() =>
        {
            return Ok(ReadChunk::default());
        }
        Err(error) => return Err(error),
    };
    let start = oversized_scan.unwrap_or(*offset);
    // The safe boundary never extends past a byte the driver has not proven. A short file at
    // `end` means the settlement record has not yet been flushed; retry on the next poll.
    let required = if end == u64::MAX { start } else { end };
    if required > 0 && file.metadata()?.len() < required {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    file.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    file.take(POLL_READ_LIMIT.min(end.saturating_sub(start)))
        .read_to_end(&mut bytes)?;
    let full = bytes.len() as u64 == POLL_READ_LIMIT;

    if oversized_scan.is_some() {
        if let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') {
            *offset = start + newline as u64 + 1;
            *oversized_scan = None;
            return Ok(ReadChunk {
                base: *offset,
                more: true,
                oversized_end: Some(*offset),
                ..ReadChunk::default()
            });
        }
        *oversized_scan = Some(start + bytes.len() as u64);
        return Ok(ReadChunk {
            base: *offset,
            more: full,
            ..ReadChunk::default()
        });
    }

    if let Some(newline) = bytes.iter().rposition(|byte| *byte == b'\n') {
        let complete = &bytes[..=newline];
        let base = start;
        let mut line_lengths = Vec::new();
        let mut line_start = 0usize;
        for (index, byte) in complete.iter().enumerate() {
            if *byte == b'\n' {
                line_lengths.push((index - line_start + 1) as u64);
                line_start = index + 1;
            }
        }
        *offset += complete.len() as u64;
        return Ok(ReadChunk {
            text: Some(String::from_utf8_lossy(complete).into_owned()),
            line_lengths,
            base,
            more: full,
            oversized_end: None,
        });
    }
    if full {
        *oversized_scan = Some(start + bytes.len() as u64);
    }
    Ok(ReadChunk {
        base: start,
        more: full,
        ..ReadChunk::default()
    })
}

/// Only a complete UTF-8 output inside the reporting limit can be a process Round Result.
pub fn process_output(path: &Path) -> Option<String> {
    let mut text = String::new();
    let file = crate::private_file::open_private_readonly(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    file.take(MAX_OUTPUT_TEXT_BYTES as u64 + 1)
        .read_to_string(&mut text)
        .ok()?;
    (text.len() <= MAX_OUTPUT_TEXT_BYTES && !text.trim().is_empty()).then_some(text)
}
