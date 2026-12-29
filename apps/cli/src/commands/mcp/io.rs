//! Bounded MCP line input and stdout/stderr framing.

use std::io::Write;

use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt};

use crate::CliError;

const MAX_MESSAGE_BYTES: usize = protocol::MAX_REQUEST_BODY_BYTES;

pub(super) enum LineRead {
    Eof,
    Line(Vec<u8>),
    TooLarge,
}

pub(super) struct LineReader<R> {
    reader: R,
    line: Vec<u8>,
    too_large: bool,
}

impl<R: AsyncBufRead + Unpin> LineReader<R> {
    pub(super) fn new(reader: R) -> Self {
        Self {
            reader,
            line: Vec::new(),
            too_large: false,
        }
    }

    /// Cancel-safe bounded line read: only `fill_buf` awaits, and partial bytes stay in `self`.
    pub(super) async fn next_line(&mut self) -> std::io::Result<LineRead> {
        loop {
            let available = self.reader.fill_buf().await?;
            if available.is_empty() {
                if self.too_large {
                    self.too_large = false;
                    self.line.clear();
                    return Ok(LineRead::TooLarge);
                }
                if self.line.is_empty() {
                    return Ok(LineRead::Eof);
                }
                return Ok(LineRead::Line(std::mem::take(&mut self.line)));
            }
            let newline = available.iter().position(|&byte| byte == b'\n');
            let take = newline.unwrap_or(available.len());
            if !self.too_large {
                if self.line.len() + take > MAX_MESSAGE_BYTES {
                    self.too_large = true;
                    self.line.clear();
                } else {
                    self.line.extend_from_slice(&available[..take]);
                }
            }
            let consumed = take + usize::from(newline.is_some());
            self.reader.consume(consumed);
            if newline.is_some() {
                if self.too_large {
                    self.too_large = false;
                    self.line.clear();
                    return Ok(LineRead::TooLarge);
                }
                return Ok(LineRead::Line(std::mem::take(&mut self.line)));
            }
        }
    }
}

pub(super) fn emit<W: Write>(stdout: &mut W, response: &Value) -> Result<(), CliError> {
    let bytes = serde_json::to_vec(response)
        .map_err(|error| CliError::Runtime(format!("could not encode MCP response: {error}")))?;
    emit_bytes(stdout, &bytes)
}

pub(super) fn emit_bytes<W: Write>(stdout: &mut W, bytes: &[u8]) -> Result<(), CliError> {
    stdout
        .write_all(bytes)
        .and_then(|()| stdout.write_all(b"\n"))
        .and_then(|()| stdout.flush())
        .map_err(|error| CliError::Runtime(format!("could not write standard output: {error}")))
}

pub(super) fn diagnostic<E: Write>(stderr: &mut E, message: &str) {
    let line = format!(
        "myrlet mcp: {}\n",
        crate::output::sanitize_terminal(message)
    );
    let _ = stderr.write_all(line.as_bytes());
    let _ = stderr.flush();
}
