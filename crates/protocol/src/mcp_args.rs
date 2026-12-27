//! Shared MCP JSON-RPC framing helpers, argument DTOs, and validation.
//!
//! Both the CLI stdio server and the Hub Remote MCP endpoint decode the same tool
//! arguments and enforce the same bounds; each transport keeps only its executor.

mod chat;
mod documents;
mod rpc;
mod task;
mod worker;

pub use chat::*;
pub use documents::*;
pub use rpc::*;
pub use task::*;
pub use worker::*;

use crate::document::{DocumentSlot, DOCUMENT_ID_RULE};
use crate::id::SpaceId;

pub fn parse_space(raw: &str) -> Result<SpaceId, String> {
    if !crate::is_space_id(raw) {
        return Err("a Space ID must be an ASCII token of at most 64 characters".to_owned());
    }
    Ok(SpaceId::new(raw))
}

pub fn parse_request_id(raw: Option<String>) -> Result<String, String> {
    let id = control_id(raw);
    if !crate::valid_control_request_id(&id) {
        return Err(INVALID_REQUEST_ID.to_owned());
    }
    Ok(id)
}

const INVALID_REQUEST_ID: &str = "request_id must be 1..=64 characters of [A-Za-z0-9_-]";

fn control_id(raw: Option<String>) -> String {
    raw.unwrap_or_else(|| random_mcp_id("mcp_"))
}

pub fn bounded_limit(
    limit: Option<usize>,
    min: usize,
    max: usize,
    name: &str,
) -> Result<(), String> {
    if let Some(limit) = limit {
        if !(min..=max).contains(&limit) {
            return Err(format!(
                "{name} must be between {min} and {max}, got {limit}"
            ));
        }
    }
    Ok(())
}

pub fn validate_doc_id(raw: &str) -> Result<(), String> {
    DocumentSlot::parse(raw)
        .map(|_| ())
        .ok_or_else(|| DOCUMENT_ID_RULE.to_owned())
}

#[cfg(test)]
mod tests;
