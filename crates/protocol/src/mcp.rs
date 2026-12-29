//! Shared MCP tool catalog, annotations, and Hub safety-mode classification.
//!
//! The local stdio server (`myrlet mcp`) and the Hub's Remote MCP endpoint serve the same
//! tool definitions so clients see one consistent schema. Tool execution differs by
//! transport: stdio reuses the CLI's Hub client, while the Hub executes in-process subject
//! to `mcp.mode`.

mod catalog;
mod frames;

pub use catalog::*;
pub use frames::{mcp_notification_frame, mcp_resync_frame};

/// Latest MCP protocol revision supported by both stdio and Remote MCP.
pub const MCP_LATEST_PROTOCOL_VERSION: &str = "2025-06-18";

/// MCP protocol revisions accepted during `initialize` and `MCP-Protocol-Version`
/// negotiation.
pub const MCP_SUPPORTED_PROTOCOL_VERSIONS: &[&str] = &["2024-11-05", "2025-03-26", "2025-06-18"];

// Keep tool names and authorization metadata exhaustive without fallback values or
// a second lookup. The wire schemas below follow this same order.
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

            fn definition(self) -> (&'static str, McpMode, bool) {
                match self { $(Self::$tool => ($name, McpMode::$mode, $worker),)* }
            }

            pub fn name(self) -> &'static str {
                self.definition().0
            }

            pub fn mode(self) -> McpMode {
                self.definition().1
            }

            pub fn worker_only(self) -> bool {
                self.definition().2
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

// Documentation contracts read both the table and this schema from mcp.rs.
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
        "timeout_seconds": {"type": "integer", "minimum": 1, "maximum": 86400, "default": 300},
        "continuation": {"type": "string", "description": "Optional opaque continuation cursor from a preceding myrlet_watch_attention result to resume a budget-bounded attention scan without skipping unvisited signals."}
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
    "description": "Return one bounded compact cross-Space operational brief for an Owner or Admin: online/offline Workers with slot usage, operational Tasks grouped by Space, bounded pending unanswered Inbox decisions and recent @owner/@admin Space Chat mentions with independent truncation/continuation cursors, and metadata-only doc:space:<id>:memory and doc:space:<id>:board pointers.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "inbox_cursor": {"type": "string", "description": "Optional pendingInboxDecisionsNextCursor from a preceding brief to continue scanning older Inbox decisions."},
        "mentions_cursor": {"type": "string", "description": "Optional recentOwnerMentionsNextCursor from a preceding brief to continue scanning older Space Chat messages."}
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
mod tests;
