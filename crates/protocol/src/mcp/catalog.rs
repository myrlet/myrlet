use std::sync::OnceLock;

use serde_json::Value;

use super::McpMode;

// Keep tool names and authorization metadata exhaustive without fallback values or
// a second lookup. The wire schemas in tools.json follow this same order.
macro_rules! tool_defs {
    ($(($tool:ident, $name:literal, $mode:ident, $worker:literal)),* $(,)?) => {
        /// One MCP tool name with its single source of mode and caller classification.
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum McpTool { $($tool,)* }

        impl McpTool {
            /// Every tool in catalog order.
            pub fn all() -> impl Iterator<Item = Self> {
                [$(Self::$tool,)*].into_iter()
            }

            pub fn parse(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$tool),)*
                    _ => None,
                }
            }

            pub fn name(self) -> &'static str {
                match self { $(Self::$tool => $name,)* }
            }

            pub fn mode(self) -> McpMode {
                match self { $(Self::$tool => McpMode::$mode,)* }
            }

            pub fn worker_only(self) -> bool {
                match self { $(Self::$tool => $worker,)* }
            }
        }
    };
}

tool_defs![
    (ListTasks, "myrlet_list_tasks", ReadOnly, false),
    (ShowTask, "myrlet_show_task", ReadOnly, false),
    (SubmitTask, "myrlet_submit_task", Full, false),
    (AppendTask, "myrlet_append_task", LightActions, false),
    (CloseTask, "myrlet_close_task", Full, false),
    (CancelTask, "myrlet_cancel_task", Full, false),
    (RetryTask, "myrlet_retry_task", Full, false),
    (ChatPost, "myrlet_chat_post", LightActions, false),
    (ChatList, "myrlet_chat_list", ReadOnly, false),
    (ListMessages, "myrlet_list_messages", ReadOnly, false),
    (AnswerMessage, "myrlet_answer_message", LightActions, false),
    (ShowDoc, "myrlet_show_doc", ReadOnly, false),
    (UpdateDoc, "myrlet_update_doc", LightActions, false),
    (WatchAttention, "myrlet_watch_attention", ReadOnly, false),
    (Stats, "myrlet_stats", ReadOnly, false),
    (ListWorkers, "myrlet_list_workers", ReadOnly, false),
    (ListRoles, "myrlet_list_roles", ReadOnly, false),
    (OwnerBrief, "myrlet_owner_brief", ReadOnly, false),
    (ClaimTask, "myrlet_claim_task", Full, true),
    (ReportProgress, "myrlet_report_progress", LightActions, true),
    (ReportResult, "myrlet_report_result", LightActions, true),
    (RegisterLink, "myrlet_register_link", LightActions, true),
    (SettleTask, "myrlet_settle_task", Full, true),
];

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

const TOOLS_JSON: &str = include_str!("tools.json");
