//! Claude Code `--output-format stream-json` events.
//!
//! Tool starts/ends pair `tool_use` and `tool_result` blocks by `tool_use_id`.
//! `task_notification` system events become notifications and an error `result` becomes an
//! error item. Subagent events (non-null `parent_tool_use_id`), stream deltas
//! (`thinking_tokens`), tool progress heartbeats, thinking, hooks, `init` (except
//! model/session), and `permission_denied` are coalesced or ignored.

use serde_json::{Map, Value};

use super::{
    completed, error, file_input, message, notification, running, string_field, summary,
    text_content, u64_field, Activity, Pending, RunFacts, Usage,
};

/// File-modifying tools whose input is reduced to paths and kind.
const FILE_TOOLS: &[&str] = &["Edit", "Write", "MultiEdit", "NotebookEdit"];

#[derive(Default)]
pub(crate) struct ClaudeParser {
    pending: Pending,
}

impl ClaudeParser {
    pub(crate) fn push(&mut self, value: &Value, facts: &mut RunFacts, out: &mut Vec<Activity>) {
        let Some(obj) = value.as_object() else {
            return;
        };
        // Only top-level events are captured; subagent events carry a parent id.
        if obj
            .get("parent_tool_use_id")
            .is_some_and(|id| !id.is_null())
        {
            return;
        }
        if let Some(session) = string_field(obj, "session_id") {
            facts.session_id = Some(session.to_owned());
        }
        match string_field(obj, "type") {
            Some("system") => self.push_system(obj, facts, out),
            Some("assistant") => self.push_assistant(obj, out),
            Some("user") => self.push_user(obj, out),
            Some("result") => self.push_result(obj, facts, out),
            // A progress heartbeat updates a tool call already represented by its `running`
            // row. It never creates a row per chunk; the archive keeps the raw heartbeat.
            Some("tool_progress") => {}
            _ => {}
        }
    }

    fn push_system(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<Activity>,
    ) {
        match string_field(obj, "subtype") {
            Some("init") => {
                if let Some(model) = string_field(obj, "model") {
                    facts.model = Some(model.to_owned());
                }
            }
            Some("task_notification") => {
                if let Some(text) =
                    string_field(obj, "summary").or_else(|| string_field(obj, "status"))
                {
                    out.push(notification(text));
                }
            }
            _ => {}
        }
    }

    fn push_assistant(&mut self, obj: &Map<String, Value>, out: &mut Vec<Activity>) {
        let Some(blocks) = content_blocks(obj) else {
            return;
        };
        for block in blocks {
            let Some(block) = block.as_object() else {
                continue;
            };
            match string_field(block, "type") {
                Some("text") => {
                    if let Some(text) = string_field(block, "text") {
                        out.push(message(text));
                    }
                }
                Some("tool_use") => {
                    let (Some(id), Some(name)) =
                        (string_field(block, "id"), string_field(block, "name"))
                    else {
                        continue;
                    };
                    let input = normalize_input(name, block.get("input"));
                    self.pending
                        .insert(id.to_owned(), (name.to_owned(), input.clone()));
                    out.push(running(id.to_owned(), name.to_owned(), input));
                }
                _ => {}
            }
        }
    }

    fn push_user(&mut self, obj: &Map<String, Value>, out: &mut Vec<Activity>) {
        let Some(blocks) = content_blocks(obj) else {
            return;
        };
        for block in blocks {
            let Some(block) = block.as_object() else {
                continue;
            };
            if string_field(block, "type") != Some("tool_result") {
                continue;
            }
            let Some(id) = string_field(block, "tool_use_id") else {
                continue;
            };
            // An end without a matching start has no name or input to report.
            let Some((name, input)) = self.pending.remove(id) else {
                continue;
            };
            let output = block.get("content").and_then(text_content);
            let is_error = block.get("is_error").and_then(Value::as_bool);
            out.push(completed(id.to_owned(), name, input, output, is_error));
        }
    }

    fn push_result(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<Activity>,
    ) {
        let text = string_field(obj, "result");
        if obj.get("is_error").and_then(Value::as_bool) == Some(true) {
            // An error result is not an assistant summary and never becomes one.
            let detail = text
                .or_else(|| string_field(obj, "terminal_reason"))
                .or_else(|| string_field(obj, "stop_reason"))
                .unwrap_or("the Harness reported an error");
            out.push(error(detail));
        } else if let Some(text) = text {
            out.push(summary(text));
        }
        if let Some(usage) = obj.get("usage").and_then(Value::as_object) {
            facts.usage = Usage {
                input_tokens: u64_field(usage, "input_tokens"),
                output_tokens: u64_field(usage, "output_tokens"),
                cache_read_tokens: u64_field(usage, "cache_read_input_tokens"),
                cache_write_tokens: u64_field(usage, "cache_creation_input_tokens"),
                reasoning_tokens: None,
            };
        }
    }

    /// Claude declares its Summary in the `result` event, so it has nothing to flush.
    pub(crate) fn finish(&mut self, _out: &mut Vec<Activity>) {}
}

/// Content blocks of an `assistant` or `user` event's nested message.
fn content_blocks(obj: &Map<String, Value>) -> Option<&Vec<Value>> {
    obj.get("message")?.as_object()?.get("content")?.as_array()
}

/// Reduce a file-modifying tool input to its path(s) and a change kind, discarding content.
fn normalize_input(name: &str, input: Option<&Value>) -> Value {
    let Some(input) = input else {
        return Value::Null;
    };
    if !FILE_TOOLS.contains(&name) {
        return input.clone();
    }
    let path = |key: &str| {
        input
            .get(key)
            .and_then(Value::as_str)
            .map(|path| vec![path.to_owned()])
            .unwrap_or_default()
    };
    match name {
        "Write" => file_input(path("file_path"), "write"),
        "NotebookEdit" => file_input(path("notebook_path"), "edit"),
        _ => file_input(path("file_path"), "edit"),
    }
}
