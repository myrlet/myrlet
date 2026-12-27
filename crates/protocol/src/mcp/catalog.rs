use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{McpTool, TOOLS_JSON};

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

/// The complete MCP tool catalog, including standard tool annotations.
pub fn mcp_tools() -> &'static [Value] {
    static TOOLS: OnceLock<Vec<Value>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        serde_json::from_str(TOOLS_JSON).expect("the embedded MCP tool schema must be valid JSON")
    })
}

/// Whether the catalog exposes `name`.
pub fn mcp_tool_exists(name: &str) -> bool {
    McpTool::parse(name).is_some()
}

/// The minimum Hub mode needed to expose `name`, or `None` for an unknown tool.
pub fn mcp_tool_mode(name: &str) -> Option<McpMode> {
    McpTool::parse(name).map(McpTool::mode)
}

/// Whether `name` is a Worker-execution tool that requires an authenticated Worker
/// credential rather than an Admin or OAuth subject.
pub fn mcp_worker_tool(name: &str) -> bool {
    McpTool::parse(name).is_some_and(McpTool::worker_only)
}

/// The subset of tools visible in `mode` to one caller class.
pub fn mcp_tools_for_caller(mode: McpMode, worker: bool) -> Vec<&'static Value> {
    mcp_tools()
        .iter()
        .filter(|tool| {
            tool.get("name")
                .and_then(Value::as_str)
                .and_then(McpTool::parse)
                .is_some_and(|tool| tool.worker_only() == worker && tool.mode() <= mode)
        })
        .collect()
}
