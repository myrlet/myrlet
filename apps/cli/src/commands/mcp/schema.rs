//! MCP `tools/list` definitions: names, descriptions, and JSON input schemas.

use std::sync::OnceLock;

use serde_json::Value;

/// The complete tool catalog served by `myrlet mcp`.
pub(super) fn tools() -> &'static [Value] {
    static TOOLS: OnceLock<Vec<Value>> = OnceLock::new();
    TOOLS.get_or_init(|| {
        serde_json::from_str(TOOLS_JSON).expect("the embedded MCP tool schema must be valid JSON")
    })
}

/// Whether the catalog exposes `name`.
pub(super) fn contains(name: &str) -> bool {
    tools()
        .iter()
        .any(|tool| tool.get("name").and_then(Value::as_str) == Some(name))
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
    }
  },
  {
    "name": "myrlet_show_task",
    "description": "Read one Task within the caller's visibility.",
    "inputSchema": {
      "type": "object",
      "properties": {"task_id": {"type": "string"}},
      "required": ["task_id"],
      "additionalProperties": false
    }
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
    }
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
    }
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
    }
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
    }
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
    }
  },
  {
    "name": "myrlet_chat_post",
    "description": "Post a Space Chat message. Explicit @mentions route through the existing Hub rules.",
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
    }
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
    }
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
    }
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
    }
  },
  {
    "name": "myrlet_show_doc",
    "description": "Read one coordinator Document: hub:memory, space:<id>:board, or space:<id>:memory.",
    "inputSchema": {
      "type": "object",
      "properties": {"doc_id": {"type": "string"}},
      "required": ["doc_id"],
      "additionalProperties": false
    }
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
    }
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
    }
  },
  {
    "name": "myrlet_stats",
    "description": "Read the Hub operations overview.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
  },
  {
    "name": "myrlet_list_workers",
    "description": "List enrolled Workers with tier, approval, and scheduling inventory.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
  },
  {
    "name": "myrlet_list_roles",
    "description": "List static Role (Task Blueprint) definitions.",
    "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}
  }
]"#;
