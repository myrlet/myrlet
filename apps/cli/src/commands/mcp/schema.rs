//! Shared MCP `tools/list` definitions re-exported for the stdio server.
//!
//! The catalog lives in `protocol` so the local stdio server and the Hub Remote MCP
//! endpoint always serve identical names, input schemas, and annotations.

use serde_json::Value;

/// The complete tool catalog served by `myrlet mcp`.
pub(super) fn tools() -> &'static [Value] {
    protocol::mcp_tools()
}

/// Whether the catalog exposes `name`.
pub(super) fn contains(name: &str) -> bool {
    protocol::mcp_tool_exists(name)
}
