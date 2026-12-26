//! Shared JSON-RPC admission and encoded response budget for HTTP and stdio MCP.

use crate::{error_response, message_id, MAX_REQUEST_BODY_BYTES};
use serde_json::Value;
use std::io::{self, Write};

pub const MCP_MAX_BATCH_ITEMS: usize = 32;
pub const MCP_MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub const MCP_LIMIT_ERROR_CODE: i64 = -32000;

/// A claim carries at most 192 KiB of serialized Context; a message/answer carries at
/// most 128 KiB of raw text plus metadata. Allow for JSON escaping inside MCP text.
const RECEIPT_RESERVE: usize = 2 * 1024 * 1024;
/// Encoded ids are at most the 2 MiB of JSON input. Reserve them *once* across a
/// batch, plus enough for each remaining error envelope, separator and closing bracket.
const ERROR_RESERVE: usize = MAX_REQUEST_BODY_BYTES + MCP_MAX_BATCH_ITEMS * 256 + 1;

/// Suppress responses only for valid notifications, not malformed requests.
pub fn mcp_reply_id(entry: &Value) -> Option<Value> {
    match entry.as_object().map(message_id) {
        Some(Ok(Some(id))) => Some(id),
        Some(Ok(None)) if entry["jsonrpc"] == "2.0" && entry["method"].is_string() => None,
        _ => Some(Value::Null),
    }
}

/// Reject the whole oversized batch before expanding a catalog or invoking a tool. Reply
/// only to requests, not notifications. A flood of malformed entries can make even the
/// errors exceed the wire limit, in which case the *unexecuted* batch is invalid as a unit.
pub fn reject_mcp_batch(entries: &[Value]) -> Option<Vec<u8>> {
    let mut responses = McpResponses::new(true);
    for id in entries.iter().filter_map(mcp_reply_id) {
        let error = error_response(id, -32600, "Batch too large; no requests executed");
        if !responses.append(&error) {
            return Some(
                error_response(Value::Null, -32600, "Batch too large; no requests executed")
                    .to_string()
                    .into_bytes(),
            );
        }
    }
    responses.finish()
}

/// Encode one entry at a time so a large result never replaces an earlier write receipt.
pub struct McpResponses {
    bytes: Vec<u8>,
    batch: bool,
    exhausted: bool,
    limit: usize,
}

impl McpResponses {
    pub fn new(batch: bool) -> Self {
        Self {
            bytes: if batch { vec![b'['] } else { Vec::new() },
            batch,
            exhausted: false,
            limit: MCP_MAX_RESPONSE_BYTES - usize::from(batch),
        }
    }

    /// Called before execution, including before a potentially mutating tools/call or
    /// events/subscribe. Once a read overflows, do not run any further batch requests.
    pub fn can_dispatch(&self) -> bool {
        !self.exhausted && self.bytes.len() + ERROR_RESERVE + RECEIPT_RESERVE <= self.limit
    }

    pub fn skip(&mut self, id: Value) {
        self.exhausted = true;
        let error = error_response(
            id,
            MCP_LIMIT_ERROR_CODE,
            "Response budget exhausted; request not executed",
        );
        self.append_error(error);
    }

    pub fn push(&mut self, response: Value) {
        let limit = self.limit;
        if self.batch {
            // The current id is part of the reply, not a future error. JSON encoding
            // it here also accounts for long strings containing escapes.
            self.limit -= ERROR_RESERVE.saturating_sub(response["id"].to_string().len());
        }
        let fits = self.append(&response);
        self.limit = limit;
        if !fits {
            self.exhausted = true;
            let error = error_response(
                response["id"].clone(),
                MCP_LIMIT_ERROR_CODE,
                "Response too large; request ran, check authoritative state before retrying",
            );
            self.append_error(error);
        }
    }

    fn append_error(&mut self, error: Value) {
        // The id and the fixed envelope were budgeted before any tool could execute.
        if !self.append(&error) {
            // Defensive fallback for an invalid caller outside the bounded transports.
            let _ = self.append(&error_response(
                Value::Null,
                MCP_LIMIT_ERROR_CODE,
                "MCP response too large",
            ));
        }
    }

    fn append(&mut self, response: &Value) -> bool {
        let start = self.bytes.len();
        if self.batch && start > 1 {
            self.bytes.push(b',');
        }
        if serde_json::to_writer(&mut *self, response).is_err() {
            self.bytes.truncate(start);
            return false;
        }
        true
    }

    pub fn finish(mut self) -> Option<Vec<u8>> {
        if self.bytes.len() == usize::from(self.batch) {
            return None;
        }
        if self.batch {
            self.bytes.push(b']');
        }
        Some(self.bytes)
    }
}

impl Write for McpResponses {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        if self.bytes.len().saturating_add(buf.len()) > self.limit {
            return Err(io::Error::other("MCP response too large"));
        }
        self.bytes.extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::success_response;
    use serde_json::json;

    #[test]
    fn oversized_single_response_replies_to_its_original_id() {
        let mut replies = McpResponses::new(false);
        replies.push(success_response(
            json!("large"),
            json!("\\".repeat(MCP_MAX_RESPONSE_BYTES / 2)),
        ));
        let bytes = replies.finish().unwrap();
        assert!(bytes.len() <= MCP_MAX_RESPONSE_BYTES);
        let reply: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(reply["id"], "large");
        assert_eq!(reply["error"]["code"], MCP_LIMIT_ERROR_CODE);
    }

    #[test]
    fn oversized_read_preserves_prior_receipt_and_marks_unexecuted_write() {
        let mut replies = McpResponses::new(true);
        let receipt = success_response(json!(1), json!({"revision": 9}));
        replies.push(receipt.clone());
        replies.push(success_response(
            json!(2),
            json!("x".repeat(MCP_MAX_RESPONSE_BYTES)),
        ));
        assert!(!replies.can_dispatch());
        replies.skip(json!("later"));
        let bytes = replies.finish().unwrap();
        assert!(bytes.len() <= MCP_MAX_RESPONSE_BYTES);
        let batch: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(batch[0], receipt);
        assert_eq!(batch[1]["id"], 2);
        assert_eq!(batch[1]["error"]["code"], MCP_LIMIT_ERROR_CODE);
        assert_eq!(batch[2]["id"], "later");
        assert!(batch[2]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("not executed"));
    }
}
