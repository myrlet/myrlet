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
        "limit": {"description": "Maximum summaries per page (default 500).", "type": "integer", "minimum": 1, "maximum": 2000},
        "status": {"description": "Match one Task lifecycle state.", "type": "string", "enum": ["draft", "held", "queued", "starting", "running", "idle", "closing", "finished", "failed", "cancelled"]},
        "parent_task_id": {"description": "Return only direct children of this Task.", "type": "string"},
        "space_id": {"description": "Only Tasks belonging to this Space.", "type": "string"},
        "claimed_worker_id": {"description": "Filter by the executing Worker, not the owner.", "type": "string"},
        "owner_worker_id": {"description": "Filter by assigned owner, not the executing Worker.", "type": "string"},
        "archived": {"description": "Include archived Tasks by default, exclude them or return only archived Tasks.", "type": "string", "enum": ["include", "exclude", "only"]},
        "cursor": {"description": "Pass nextCursor from the previous page to continue.", "type": "string"}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_show_task",
    "description": "Read a visible Task by ID to check its current state and control availability.",
    "inputSchema": {
      "type": "object",
      "properties": {"task_id": {"description": "Bare Task ID, without a task: prefix.", "type": "string"}},
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_submit_task",
    "description": "Submit a Task for execution as Owner or Admin. It queues once all sibling dependencies are satisfied.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "title": {"description": "Short name displayed in Task lists.", "type": "string"},
        "prompt": {"description": "Instructions appended after the Role prompt; required unless the Role supplies a prompt.", "type": "string"},
        "role": {"description": "Blueprint name supplying a Named Prompt and defaults for omitted fields.", "type": "string"},
        "handle": {"description": "Readable Chat mention name, unique among active Tasks in the Space.", "type": "string"},
        "priority": {"description": "Claim order among eligible Tasks; defaults to the Role priority or normal.", "type": "string", "enum": ["high", "normal", "low"]},
        "parent_task_id": {"description": "Group under this Task without waiting for it.", "type": "string"},
        "source_task_id": {"description": "Record provenance, not a scheduling dependency.", "type": "string"},
        "depends_on": {"description": "Same-Space siblings that must finish; idle, failed or cancelled does not count.", "type": "array", "items": {"type": "string"}},
        "depends_on_idle": {"description": "Same-Space siblings that must settle durably idle or finish; interrupts do not count.", "type": "array", "items": {"type": "string"}},
        "space_id": {"description": "Destination Space; defaults to the Role’s Space or general.", "type": "string"},
        "tags": {"description": "Labels merged with Role tags; not scheduling requirements.", "type": "array", "items": {"type": "string"}},
        "capabilities": {"description": "Hard scheduling constraint: Workers must provide every listed Hub capability.", "type": "array", "items": {"type": "string"}},
        "input": {"description": "Any JSON value to supply as Task input."},
        "expected_output": {"description": "Any JSON value describing the desired output, not a Hub-enforced check."},
        "external_references": {"description": "Reference strings supplied as Task context, not Deliverable Links.", "type": "array", "items": {"type": "string"}},
        "preferred_worker_id": {"description": "Soft preference; another eligible Worker may claim.", "type": "string"},
        "preferred_executor_kind": {"description": "Soft Harness preference; does not restrict eligibility.", "type": "string", "enum": ["claude", "codex", "pi", "acp", "process"]},
        "preferred_executor_name": {"description": "Soft preference for a named ACP Executor instance.", "type": "string"},
        "preferred_model": {"description": "Soft model preference passed verbatim to supporting Harnesses.", "type": "string"},
        "timeout_seconds": {"description": "Whole execution limit, including idle time and graceful drain; append does not reset it.", "type": "integer", "minimum": 1},
        "completion_policy": {"description": "auto finishes and releases the Slot after normal Round 1. Use manual to stay idle for Chat or append between Rounds (PRs, standing reviewers); default is the Role policy or auto.", "type": "string", "enum": ["auto", "manual"]},
        "idempotency_key": {"description": "Reuse the same key for a retry of this operation; generated if omitted.", "type": "string"}
      },
      "required": ["title"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_append_task",
    "description": "Steer a running Task or start its next Round from idle. Acceptance does not mean the work finished.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Bare Task ID, without a task: prefix.", "type": "string"},
        "message": {"description": "New input for this live Task, not a replacement prompt.", "type": "string"},
        "request_id": {"description": "Reuse this ID after an uncertain response to avoid duplicate control; generated if omitted.", "type": "string"},
        "after_round": {"description": "Require this open Round while running or last settled Round while idle; not a wait.", "type": "integer", "minimum": 1}
      },
      "required": ["task_id", "message"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_close_task",
    "description": "Request graceful shutdown: reject new input and drain accepted work. Acceptance is not Finish.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Bare Task ID, without a task: prefix.", "type": "string"},
        "request_id": {"description": "Reuse this ID after an uncertain response to avoid duplicate control; generated if omitted.", "type": "string"}
      },
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_cancel_task",
    "description": "Cancel a non-terminal Task rather than draining it with close. This does not cancel its dependents.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Bare Task ID, without a task: prefix.", "type": "string"},
        "reason": {"description": "Explain why the Task is being cancelled.", "type": "string"},
        "idempotency_key": {"description": "Reuse the same key for a retry of this operation; generated if omitted.", "type": "string"}
      },
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_retry_task",
    "description": "Create a new Task from the same definition with the original as sourceTaskId. The original stays unchanged.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Source Task ID to copy, not a live Session to resume.", "type": "string"},
        "idempotency_key": {"description": "Reuse the same key for a retry of this operation; generated if omitted.", "type": "string"}
      },
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_chat_post",
    "description": "Post to Space Chat; omit mentions for a passive notice. Task mentions can steer running work or start a new Round on an idle Task; check deliveries.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "space_id": {"description": "Space ID without the space: prefix.", "type": "string"},
        "message": {"description": "Markdown; @task:<id>, @role:<name> and @<handle> can wake Tasks even in notices. @owner and @admin signal coordinator attention.", "type": "string"},
        "from_task_id": {"description": "Active claim of the sending Worker with Space collaborate access. Omit for a standalone Owner or Admin post.", "type": "string"},
        "intent": {"description": "notice (default) is outside Pending Decisions. Use decision with from_task_id to request an Owner answer in Web Pending Decisions.", "type": "string", "enum": ["notice", "decision"]},
        "choices": {
          "description": "Up to 16 suggestions for decision only; omit for a free-text question.",
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "id": {"description": "Unique choice ID: 1–32 letters, digits, underscores or hyphens (ASCII).", "type": "string"},
              "label": {"description": "Nonblank display text, up to 256 UTF-8 bytes.", "type": "string"}
            },
            "required": ["id", "label"],
            "additionalProperties": false
          }
        },
        "idempotency_key": {"description": "Reuse the same key for a retry of this operation; generated if omitted.", "type": "string"}
      },
      "required": ["space_id", "message"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_chat_list",
    "description": "Page through one readable Space’s Chat history, newest first.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "space_id": {"description": "Space ID without the space: prefix.", "type": "string"},
        "limit": {"description": "Page size (default 20, maximum 50).", "type": "integer", "minimum": 1, "maximum": 50},
        "before": {"description": "Pass nextCursor from the previous page for older posts.", "type": "string"}
      },
      "required": ["space_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_list_messages",
    "description": "Read the shared Inbox newest first without changing its read markers.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "limit": {"description": "Page size (default 20, maximum 50).", "type": "integer", "minimum": 1, "maximum": 50},
        "cursor": {"description": "Pass nextCursor from the previous page to continue.", "type": "string"}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_answer_message",
    "description": "Record one answer to a pending Inbox decision as Owner or Admin. Check appendResult separately for delivery to the originating Task.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "message_id": {"description": "Bare ID of the unanswered decision, not the Task ID.", "type": "string"},
        "choice_id": {"description": "One offered choice ID instead of text.", "type": "string"},
        "text": {"description": "Nonblank free-text answer up to 60 KiB instead of choice_id.", "type": "string"},
        "idempotency_key": {"description": "Reuse the same key for a retry of this operation; generated if omitted.", "type": "string"}
      },
      "required": ["message_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_show_doc",
    "description": "Read a coordinator Document and its revision before replacing it.",
    "inputSchema": {
      "type": "object",
      "properties": {"doc_id": {"description": "Use hub:memory, space:<id>:memory or space:<id>:board.", "type": "string"}},
      "required": ["doc_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_update_doc",
    "description": "Replace the entire Document as Owner or Admin. If the revision changed, reread and reconcile before retrying.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "doc_id": {"description": "Use hub:memory, space:<id>:memory or space:<id>:board.", "type": "string"},
        "markdown": {"description": "Complete replacement Markdown, not a patch.", "type": "string"},
        "expected_revision": {"description": "Revision returned by show_doc; use 0 for the first write.", "type": "integer", "minimum": 0}
      },
      "required": ["doc_id", "markdown", "expected_revision"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_watch_attention",
    "description": "Wait for attention signals such as pending decisions or coordinator mentions. Check the returned signals on timeout.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "space_id": {"description": "Limit Chat mention scanning to one Space.", "type": "string"},
        "timeout_seconds": {"description": "Maximum wait in seconds (default 300).", "type": "integer", "minimum": 1, "maximum": 86400, "default": 300},
        "continuation": {"description": "Remote MCP only: resume a bounded scan with its opaque continuation; stdio rejects it.", "type": "string"}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_stats",
    "description": "Inspect Worker connectivity, Task counts by status and the queued backlog.",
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
    "description": "List Task blueprints to choose a role and inspect its defaults before submission.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false},
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_owner_brief",
    "description": "Summarize Worker slots, Tasks by Space, pending Inbox decisions, coordinator mentions and Document pointers. Page decisions and mentions independently.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "inbox_cursor": {"description": "Use pendingInboxDecisionsNextCursor to scan older Inbox decisions.", "type": "string"},
        "mentions_cursor": {"description": "Use recentOwnerMentionsNextCursor to scan older Chat messages.", "type": "string"}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_claim_task",
    "description": "Claim eligible queued work as a Worker and open Round 1 on a fresh claim. No eligible match on claim-next returns null.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Explicit queued Task; omit for the highest-priority eligible Task.", "type": "string"},
        "slot_id": {"description": "Worker Slot from slot-1 through slot-256.", "type": "string"},
        "capabilities": {"description": "Capabilities this Worker offers for matching hard Task requirements.", "type": "array", "items": {"type": "string"}},
        "executor_kind": {"description": "Executor offered for the claim, not a submitter preference.", "type": "string", "enum": ["claude", "codex", "pi", "acp", "process"]}
      },
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_report_progress",
    "description": "Replace the current Round’s Progress snapshot as the claiming Worker. The inline progress step array is required on both transports.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Bare Task ID, without a task: prefix.", "type": "string"},
        "round_number": {"description": "Open Round number; omit to resolve it from the claim.", "type": "integer", "minimum": 1},
        "progress": {
          "description": "All steps including completed ones; an empty array explicitly clears the plan.",
          "type": "array",
          "items": {
            "type": "object",
            "properties": {
              "index": {"description": "Unique positive step number, stable across snapshots.", "type": "integer", "minimum": 1},
              "title": {"description": "Nonblank name for this step.", "type": "string"},
              "status": {"description": "Current step state, not the overall Task state.", "type": "string", "enum": ["pending", "running", "blocked", "done", "skipped"]},
              "detail": {"description": "Optional update or explanation of a blocker.", "type": "string"},
              "estimateMin": {"description": "Planned whole minutes, at least one even for completed steps.", "type": "integer", "minimum": 1},
              "startedAtMs": {"description": "Actual start in Unix milliseconds; omit until started.", "type": "integer", "minimum": 0},
              "endedAtMs": {"description": "Actual end in Unix milliseconds, no earlier than the start.", "type": "integer", "minimum": 0}
            },
            "required": ["index", "title", "status", "estimateMin"],
            "additionalProperties": false
          }
        },
        "observed_at_ms": {"description": "Observation time in Unix milliseconds; omit to let the reporter timestamp it.", "type": "integer", "minimum": 0}
      },
      "required": ["task_id", "progress"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_report_result",
    "description": "Report Task Markdown or a specific Round’s output and Usage as the claiming Worker. Neither settles the Round.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Bare Task ID, without a task: prefix.", "type": "string"},
        "round_number": {"description": "Set for Round output and Usage; omit for the Task-wide Result.", "type": "integer", "minimum": 1},
        "text": {"description": "Markdown to report. Remote Task Results require text or clear; stdio can read local result.md if omitted.", "type": "string"},
        "clear": {"description": "Set true to remove the Task Result; omit round_number and text.", "type": "boolean"},
        "usage": {"description": "Usage for the specified Round only, not Task-wide totals.", "type": "object"},
        "observed_at_ms": {"description": "Observation time in Unix milliseconds; omit to let the reporter timestamp it.", "type": "integer", "minimum": 0}
      },
      "required": ["task_id"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": true, "openWorldHint": false}
  },
  {
    "name": "myrlet_register_link",
    "description": "Add an HTTP(S) Link to the claimed Task’s Deliverable without fetching the URL.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Bare Task ID, without a task: prefix.", "type": "string"},
        "url": {"description": "External HTTP(S) URL to register.", "type": "string"},
        "title": {"description": "Optional display label for the Link.", "type": "string"}
      },
      "required": ["task_id", "url"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": false, "idempotentHint": false, "openWorldHint": false}
  },
  {
    "name": "myrlet_settle_task",
    "description": "Settle idle to keep the claim, or finish or fail to release it. Only the claiming Worker can report these outcomes.",
    "inputSchema": {
      "type": "object",
      "properties": {
        "task_id": {"description": "Bare Task ID, without a task: prefix.", "type": "string"},
        "outcome": {"description": "idle keeps the Slot; finished releases it normally; failed records abnormal termination.", "type": "string", "enum": ["idle", "finished", "failed"]},
        "diagnostic": {"description": "Failure detail for a zero-Round termination.", "type": "string"},
        "round_number": {"description": "Round to settle; defaults to the open Round.", "type": "integer", "minimum": 1}
      },
      "required": ["task_id", "outcome"],
      "additionalProperties": false
    },
    "annotations": {"readOnlyHint": false, "destructiveHint": true, "idempotentHint": false, "openWorldHint": false}
  }
]"#;

#[cfg(test)]
mod tests;
