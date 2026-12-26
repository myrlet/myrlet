//! Shared MCP tool catalog, annotations, and Hub safety-mode classification.
//!
//! The local stdio server (`myrlet mcp`) and the Hub's Remote MCP endpoint serve the same
//! tool definitions so clients see one consistent schema. Tool execution differs by
//! transport: stdio reuses the CLI's Hub client, while the Hub executes in-process subject
//! to `mcp.mode`.

use std::sync::OnceLock;

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Both transports forward only complete catalog occurrences, never same-name cache
/// invalidations. An explicit Hub resync has its own envelope rather than an occurrence.
pub fn mcp_notification_frame(event: &crate::HubStreamEvent, gap: bool) -> Option<Value> {
    let payload = &event.payload;
    let mut data = if event.kind == crate::EVENT_RESYNC_REQUIRED {
        serde_json::json!({
            "eventId": payload.get("eventId"),
            "name": crate::EVENT_RESYNC_REQUIRED,
            "timestamp": crate::format_rfc3339_utc(event.created_at_ms),
            "data": payload,
            "resyncRequired": true,
        })
    } else {
        let name = crate::EventName::parse(&event.kind)?.as_str();
        let id = payload.get("eventId")?.as_str()?;
        let timestamp = payload.get("timestamp")?.as_str()?;
        if id.is_empty() || timestamp.is_empty() || payload.get("name")?.as_str()? != name {
            return None;
        }
        serde_json::json!({
            "eventId": id,
            "name": name,
            "timestamp": timestamp,
            "data": payload.get("data")?.as_object()?,
        })
    };
    if gap {
        data["resyncRequired"] = Value::Bool(true);
    }
    Some(serde_json::json!({
        "jsonrpc": "2.0",
        "method": "notifications/message",
        "params": { "level": "info", "logger": "myrlet", "data": data },
    }))
}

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

/// One MCP tool name with its single source of mode and caller classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum McpTool {
    ListTasks,
    ShowTask,
    SubmitTask,
    AppendTask,
    CloseTask,
    CancelTask,
    RetryTask,
    ChatPost,
    ChatList,
    ListMessages,
    AnswerMessage,
    ShowDoc,
    UpdateDoc,
    WatchAttention,
    Stats,
    ListWorkers,
    ListRoles,
    OwnerBrief,
    ClaimTask,
    ReportProgress,
    ReportResult,
    RegisterLink,
    SettleTask,
}

/// One MCP tool's single definition: its catalog name, Hub mode, and caller class.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ToolDef {
    tool: McpTool,
    name: &'static str,
    mode: McpMode,
    worker_only: bool,
}

/// The one ordered tool table: `TOOLS_JSON` mirrors this list for wire schemas and
/// annotations, and every Rust classification derives from it.
macro_rules! tool_defs {
    ($(($tool:ident, $name:literal, $mode:ident, $worker:literal)),* $(,)?) => {
        &[$(ToolDef {
            tool: McpTool::$tool,
            name: $name,
            mode: McpMode::$mode,
            worker_only: $worker,
        }),*]
    };
}

const TOOL_DEFS: &[ToolDef] = tool_defs![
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

impl McpTool {
    /// Every tool in catalog order.
    pub fn all() -> impl Iterator<Item = Self> {
        TOOL_DEFS.iter().map(|def| def.tool)
    }

    fn definition(self) -> &'static ToolDef {
        TOOL_DEFS
            .iter()
            .find(|def| def.tool == self)
            .expect("every McpTool has one ToolDef")
    }

    pub fn parse(name: &str) -> Option<Self> {
        TOOL_DEFS
            .iter()
            .find(|def| def.name == name)
            .map(|def| def.tool)
    }

    pub fn name(self) -> &'static str {
        self.definition().name
    }

    pub fn mode(self) -> McpMode {
        self.definition().mode
    }

    pub fn worker_only(self) -> bool {
        self.definition().worker_only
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
                .is_some_and(|tool| {
                    let def = tool.definition();
                    def.worker_only == worker && def.mode <= mode
                })
        })
        .collect()
}

const TOOLS_JSON: &str = r#"[
  {
    "name": "myrlet_list_tasks",
    "description": "List Task summaries newest-first. Filters combine with AND; cursor continues from a previous page.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "limit": {"type": "integer", "minimum": 1, "maximum": 2000},
        "status": {"type": "string", "enum": ["draft", "held", "queued", "starting", "running", "idle", "closing", "finished", "failed", "cancelled"]},
        "parent_task_id": {"type": "string"},
        "space_id": {"type": "string"},
        "claimed_worker_id": {"type": "string"},
        "owner_worker_id": {"type": "string"},
        "archived": {"type": "string", "enum": ["include", "exclude", "only"]},
        "cursor": {"type": "string"}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_show_task",
    "description": "Read one Task within the caller's visibility.",
    "inputSchema": {
      "type": "object",
      "properties": {"task_id": {"type": "string"}},
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_submit_task",
    "description": "Submit an execution Task. Supports role, handle, depends_on, and the inline TaskDefinition fields.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "title": {"type": "string"},
        "prompt": {"type": "string"},
        "role": {"type": "string"},
        "handle": {"type": "string"},
        "priority": {"type": "string", "enum": ["high", "normal", "low"]},
        "parent_task_id": {"type": "string"},
        "source_task_id": {"type": "string"},
        "depends_on": {"type": "array", "items": {"type": "string"}},
        "depends_on_idle": {"type": "array", "items": {"type": "string"}},
        "space_id": {"type": "string"},
        "tags": {"type": "array", "items": {"type": "string"}},
        "capabilities": {"type": "array", "items": {"type": "string"}},
        "input": {},
        "expected_output": {},
        "external_references": {"type": "array", "items": {"type": "string"}},
        "preferred_worker_id": {"type": "string"},
        "preferred_executor_kind": {"type": "string", "enum": ["claude", "codex", "pi", "acp", "process"]},
        "preferred_executor_name": {"type": "string"},
        "preferred_model": {"type": "string"},
        "timeout_seconds": {"type": "integer", "minimum": 1},
        "completion_policy": {"type": "string", "enum": ["auto", "manual"]},
        "idempotency_key": {"type": "string"}
      },
      "required": ["title"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_append_task",
    "description": "Append one message to a live Task, or start the next Round from idle, through the existing live-control contract.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "message": {"type": "string"},
        "request_id": {"type": "string"},
        "after_round": {"type": "integer", "minimum": 1}
      },
      "required": ["task_id", "message"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_close_task",
    "description": "Gracefully close a live Task, draining accepted work first.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "request_id": {"type": "string"}
      },
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_cancel_task",
    "description": "Cancel a non-terminal Task.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "reason": {"type": "string"},
        "idempotency_key": {"type": "string"}
      },
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_retry_task",
    "description": "Submit a new Task with the same definition and sourceTaskId; never cancels or replaces the source.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "idempotency_key": {"type": "string"}
      },
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_chat_post",
    "description": "Post to Space Chat. For a passive update, omit mentions and use bare IDs. Even in a notice, @task:<id>, @role:<name> and @<handle> use append in the same Space and can steer a running Task or start a new Round on an idle Task. @owner and @admin signal coordinator attention. Check deliveries for each target.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "space_id": {"type": "string"},
        "message": {"type": "string"},
        "from_task_id": {"type": "string"},
        "intent": {"type": "string", "enum": ["notice", "decision"]},
        "choices": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": {"type": "string"},
              "label": {"type": "string"}
            },
            "required": ["id", "label"],
            "additionalProperties": false
          }
        },
        "idempotency_key": {"type": "string"}
      },
      "required": ["space_id", "message"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_chat_list",
    "description": "List newest-first Space Chat messages.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "space_id": {"type": "string"},
        "limit": {"type": "integer", "minimum": 1, "maximum": 50},
        "before": {"type": "string"}
      },
      "required": ["space_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_list_messages",
    "description": "List newest-first shared operator Inbox messages.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "limit": {"type": "integer", "minimum": 1, "maximum": 50},
        "cursor": {"type": "string"}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_answer_message",
    "description": "Answer one open Inbox decision request and forward the response to its originating Task.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "message_id": {"type": "string"},
        "choice_id": {"type": "string"},
        "text": {"type": "string"},
        "idempotency_key": {"type": "string"}
      },
      "required": ["message_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_show_doc",
    "description": "Read one coordinator Document: hub:memory, space:<id>:board, or space:<id>:memory.",
    "inputSchema": {
      "type": "object",
      "properties": {"doc_id": {"type": "string"}},
      "required": ["doc_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_update_doc",
    "description": "Replace one coordinator Document under optimistic locking with expected_revision.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "doc_id": {"type": "string"},
        "markdown": {"type": "string"},
        "expected_revision": {"type": "integer", "minimum": 0}
      },
      "required": ["doc_id", "markdown", "expected_revision"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_watch_attention",
    "description": "Wait for high-signal Owner attention signals, returning observed signals on timeout.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "space_id": {"type": "string"},
        "timeout_seconds": {"type": "integer", "minimum": 1, "maximum": 86400, "default": 300}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_stats",
    "description": "Read the Hub operations overview.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_list_workers",
    "description": "List enrolled Workers with tier, approval, and scheduling inventory.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_list_roles",
    "description": "List static Role (Task Blueprint) definitions.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_owner_brief",
    "description": "Return one bounded compact cross-Space operational brief for an Owner or Admin: online/offline Workers with slot usage, operational Tasks grouped by Space, bounded pending unanswered Inbox decisions with truncation/continuation cursor, recent @owner/@admin Space Chat messages, and doc:space:<id>:memory and doc:space:<id>:board pointers.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "inbox_cursor": {"type": "string", "description": "Optional pendingInboxDecisionsNextCursor from a preceding brief to continue scanning older Inbox decisions."}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_claim_task",
    "description": "Claim the next highest-priority eligible queued Task or one explicit Task as the authenticated Worker, optionally reporting the opening Round.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "slot_id": {"type": "string"},
        "capabilities": {"type": "array", "items": {"type": "string"}},
        "executor_kind": {"type": "string", "enum": ["claude", "codex", "pi", "acp", "process"]}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_report_progress",
    "description": "Report the latest Round-local Progress snapshot for a Task claimed by the authenticated Worker. The inline progress step array is required on both MCP transports; use the CLI myrlet progress command to sync rounds/<n>/progress.json.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "round_number": {"type": "integer", "minimum": 1},
        "progress": {
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "index": {"type": "integer", "minimum": 1},
              "title": {"type": "string"},
              "status": {"type": "string", "enum": ["pending", "running", "blocked", "done", "skipped"]},
              "detail": {"type": "string"},
              "estimateMin": {"type": "integer", "minimum": 1},
              "startedAtMs": {"type": "integer", "minimum": 0},
              "endedAtMs": {"type": "integer", "minimum": 0}
            },
            "required": ["index", "title", "status", "estimateMin"],
            "additionalProperties": false
          }
        },
        "observed_at_ms": {"type": "integer", "minimum": 0}
      },
      "required": ["task_id", "progress"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_report_result",
    "description": "Report the Task Result Markdown (or a Round-owned Result and Usage) for a Task claimed by the authenticated Worker.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "round_number": {"type": "integer", "minimum": 1},
        "text": {"type": "string"},
        "clear": {"type": "boolean"},
        "usage": {"type": "object"},
        "observed_at_ms": {"type": "integer", "minimum": 0}
      },
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_register_link",
    "description": "Register one external HTTP(S) Link on a Task Deliverable as the claiming Worker.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "url": {"type": "string"},
        "title": {"type": "string"}
      },
      "required": ["task_id", "url"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_settle_task",
    "description": "Settle the open Round (idle), or finish or fail a Task claimed by the authenticated Worker through the ordered lifecycle contract.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"type": "string"},
        "outcome": {"type": "string", "enum": ["idle", "finished", "failed"]},
        "diagnostic": {"type": "string"},
        "round_number": {"type": "integer", "minimum": 1}
      },
      "required": ["task_id", "outcome"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
  }
]"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_and_tool_enum_stay_in_sync() {
        let catalog: Vec<_> = mcp_tools()
            .iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        let enum_names: Vec<_> = McpTool::all().map(McpTool::name).collect();
        assert_eq!(catalog, enum_names);
        for tool in McpTool::all() {
            assert_eq!(McpTool::parse(tool.name()), Some(tool));
        }
    }

    #[test]
    fn chat_post_describes_passive_and_active_delivery() {
        let post = mcp_tools()
            .iter()
            .find(|tool| tool["name"] == McpTool::ChatPost.name())
            .unwrap();
        let description = post["description"].as_str().unwrap();
        assert!(description.contains("omit mentions"));
        assert!(description.contains("start a new Round on an idle Task"));
    }

    #[test]
    fn every_tool_has_all_standard_annotations() {
        for tool in mcp_tools() {
            let name = tool["name"].as_str().unwrap();
            let annotations = tool["annotations"].as_object().unwrap();
            for key in [
                "readOnlyHint",
                "destructiveHint",
                "idempotentHint",
                "openWorldHint",
            ] {
                assert!(
                    annotations.get(key).is_some_and(Value::is_boolean),
                    "{name} is missing boolean {key}"
                );
            }
        }
    }

    #[test]
    fn mode_classification_covers_every_tool_once() {
        for tool in mcp_tools() {
            let name = tool["name"].as_str().unwrap();
            assert!(mcp_tool_mode(name).is_some(), "{name} has no mode");
        }
        assert_eq!(
            mcp_tools_for_caller(McpMode::ReadOnly, false)
                .iter()
                .filter(|tool| tool["annotations"]["readOnlyHint"] != Value::Bool(true))
                .count(),
            0,
            "read_only must expose only readOnlyHint tools"
        );
        assert!(!McpMode::ReadOnly.allows("myrlet_append_task"));
        assert!(McpMode::LightActions.allows("myrlet_append_task"));
        assert!(!McpMode::LightActions.allows("myrlet_submit_task"));
        assert!(McpMode::Full.allows("myrlet_submit_task"));
        assert_eq!(McpMode::parse("read_only"), Some(McpMode::ReadOnly));
        assert_eq!(McpMode::parse("light_actions"), Some(McpMode::LightActions));
        assert_eq!(McpMode::parse("full"), Some(McpMode::Full));
        assert_eq!(McpMode::parse("admin"), None);
    }

    #[test]
    fn report_progress_requires_progress_in_the_shared_schema() {
        let tool = mcp_tools()
            .iter()
            .find(|tool| tool["name"] == "myrlet_report_progress")
            .expect("report_progress tool");
        assert_eq!(
            tool["inputSchema"]["required"],
            serde_json::json!(["task_id", "progress"])
        );
    }

    #[test]
    fn read_only_mode_matches_the_documented_admin_catalog() {
        let names: Vec<_> = mcp_tools_for_caller(McpMode::ReadOnly, false)
            .into_iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            vec![
                "myrlet_list_tasks",
                "myrlet_show_task",
                "myrlet_chat_list",
                "myrlet_list_messages",
                "myrlet_show_doc",
                "myrlet_watch_attention",
                "myrlet_stats",
                "myrlet_list_workers",
                "myrlet_list_roles",
                "myrlet_owner_brief",
            ]
        );
    }

    #[test]
    fn caller_visibility_splits_worker_and_admin_catalogs() {
        let admin: Vec<_> = mcp_tools_for_caller(McpMode::Full, false)
            .into_iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        let worker: Vec<_> = mcp_tools_for_caller(McpMode::Full, true)
            .into_iter()
            .map(|tool| tool["name"].as_str().unwrap())
            .collect();
        assert!(admin.contains(&"myrlet_list_tasks"));
        assert!(!admin.contains(&"myrlet_claim_task"));
        assert_eq!(
            worker,
            vec![
                "myrlet_claim_task",
                "myrlet_report_progress",
                "myrlet_report_result",
                "myrlet_register_link",
                "myrlet_settle_task",
            ]
        );
        assert!(mcp_tools_for_caller(McpMode::ReadOnly, true).is_empty());
        assert!(!mcp_tools_for_caller(McpMode::LightActions, true)
            .iter()
            .any(|tool| tool["name"] == "myrlet_claim_task"));
    }

    #[test]
    fn report_progress_requires_inline_progress() {
        let tool = mcp_tools()
            .iter()
            .find(|tool| tool["name"] == "myrlet_report_progress")
            .expect("report_progress tool");
        let required: Vec<_> = tool["inputSchema"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        assert_eq!(required, vec!["task_id", "progress"]);
        assert!(tool["description"]
            .as_str()
            .unwrap()
            .contains("inline progress step array is required"));
    }
}
