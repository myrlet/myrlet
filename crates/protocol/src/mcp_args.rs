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
        return Err(format!(
            "a Space ID must be an ASCII token of at most 64 characters, got {raw:?}"
        ));
    }
    Ok(SpaceId::new(raw))
}

pub fn parse_request_id(raw: Option<String>) -> Result<String, String> {
    match raw {
        Some(id) if !crate::valid_control_request_id(&id) => {
            Err("request_id must be 1..=64 characters of [A-Za-z0-9_-]".to_owned())
        }
        Some(id) => Ok(id),
        None => Ok(random_mcp_id("mcp_")),
    }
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
        .ok_or_else(|| format!("{DOCUMENT_ID_RULE}, got {raw:?}"))
}

#[cfg(test)]
mod tests;
