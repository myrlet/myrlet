//! Shared MCP tool catalog, annotations, and Hub safety-mode classification.
//!
//! The local stdio server (`myrlet mcp`) and the Hub's Remote MCP endpoint serve the same
//! tool definitions so clients see one consistent schema. Tool execution differs by
//! transport: stdio reuses the CLI's Hub client, while the Hub executes in-process subject
//! to `mcp.mode`.

mod catalog;
mod frames;

pub use catalog::*;
pub use frames::mcp_notification_frame;

use serde::{Deserialize, Serialize};

/// Latest MCP protocol revision supported by both stdio and Remote MCP.
pub const MCP_LATEST_PROTOCOL_VERSION: &str = "2025-06-18";

/// MCP protocol revisions accepted during `initialize` and `MCP-Protocol-Version`
/// negotiation.
pub const MCP_SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

/// Hub-hosted Remote MCP capability mode (`mcp.mode` in `hub.yaml`).
///
/// Modes are ordered: `ReadOnly < LightActions < Full`. A mode exposes every tool whose
/// minimum required mode it meets.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum McpMode {
    #[default]
    ReadOnly,
    LightActions,
    Full,
}

impl McpMode {
    /// Canonical `hub.yaml` and error-message token.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::LightActions => "light_actions",
            Self::Full => "full",
        }
    }

    /// Parse the canonical `hub.yaml` token; anything else is refused.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "read_only" => Some(Self::ReadOnly),
            "light_actions" => Some(Self::LightActions),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    /// Whether this mode exposes `tool`.
    pub fn allows(self, tool: &str) -> bool {
        mcp_tool_mode(tool).is_some_and(|required| required <= self)
    }
}

#[cfg(test)]
mod tests;
