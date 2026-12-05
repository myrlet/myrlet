//! Codex `exec --json` events.
//!
//! Tool starts/ends pair `item.started` and `item.completed` by `item.id`. `agent_message`
//! items are Messages, and the last one is also the Summary. An `error` item and a failed
//! turn become error items. Codex never emits a model name.

use serde_json::{Map, Value};

use super::{
    completed, error, file_input, message, running, string_field, summary, u64_field, Activity,
    Pending, RunFacts, Usage,
};

#[derive(Default)]
pub(crate) struct CodexParser {
    pending: Pending,
    last_message: Option<String>,
}

impl CodexParser {
    pub(crate) fn push(&mut self, value: &Value, facts: &mut RunFacts, out: &mut Vec<Activity>) {
        let Some(obj) = value.as_object() else {
            return;
        };
        match string_field(obj, "type") {
            Some("thread.started") => {
                if let Some(thread) = string_field(obj, "thread_id") {
                    facts.session_id = Some(thread.to_owned());
                }
            }
            Some("item.started") => self.push_started(obj, out),
            Some("item.completed") => self.push_completed(obj, out),
            Some("turn.completed") => self.push_usage(obj, facts),
            Some("turn.failed") | Some("error") | Some("stream_error") => {
                push_error(obj, out);
            }
            _ => {}
        }
    }

    fn push_started(&mut self, obj: &Map<String, Value>, out: &mut Vec<Activity>) {
        let Some(item) = obj.get("item").and_then(Value::as_object) else {
            return;
        };
        let (Some(id), Some(kind)) = (string_field(item, "id"), string_field(item, "type")) else {
            return;
        };
        let Some(input) = tool_input(kind, item) else {
            return;
        };
        self.pending
            .insert(id.to_owned(), (kind.to_owned(), input.clone()));
        out.push(running(id.to_owned(), kind.to_owned(), input));
    }

    fn push_completed(&mut self, obj: &Map<String, Value>, out: &mut Vec<Activity>) {
        let Some(item) = obj.get("item").and_then(Value::as_object) else {
            return;
        };
        let (Some(id), Some(kind)) = (string_field(item, "id"), string_field(item, "type")) else {
            return;
        };
        if kind == "agent_message" {
            if let Some(text) = string_field(item, "text") {
                self.last_message = Some(text.to_owned());
                out.push(message(text));
            }
            return;
        }
        if kind == "error" {
            if let Some(text) = string_field(item, "message") {
                out.push(error(text));
            }
            return;
        }
        let Some((name, input)) = self.pending.remove(id) else {
            return;
        };
        let output = string_field(item, "aggregated_output").map(str::to_owned);
        let is_error = item
            .get("exit_code")
            .and_then(Value::as_i64)
            .map(|code| code != 0);
        out.push(completed(id.to_owned(), name, input, output, is_error));
    }

    fn push_usage(&mut self, obj: &Map<String, Value>, facts: &mut RunFacts) {
        let Some(usage) = obj.get("usage").and_then(Value::as_object) else {
            return;
        };
        let input = u64_field(usage, "input_tokens");
        let cached = u64_field(usage, "cached_input_tokens");
        facts.usage = Usage {
            // `inputTokens` always means non-cached input.
            input_tokens: input.map(|total| total.saturating_sub(cached.unwrap_or(0))),
            output_tokens: u64_field(usage, "output_tokens"),
            cache_read_tokens: cached,
            cache_write_tokens: u64_field(usage, "cache_write_input_tokens"),
            reasoning_tokens: u64_field(usage, "reasoning_output_tokens"),
        };
    }

    /// Emit the Summary once the stream ends, since only then is the last message known.
    pub(crate) fn finish(&mut self, out: &mut Vec<Activity>) {
        if let Some(text) = self.last_message.take() {
            out.push(summary(text));
        }
    }
}

/// Emit one error item from a failed turn or stream error.
fn push_error(obj: &Map<String, Value>, out: &mut Vec<Activity>) {
    let text = string_field(obj, "message")
        .or_else(|| obj.get("error").and_then(Value::as_str))
        .or_else(|| {
            obj.get("error")
                .and_then(Value::as_object)
                .and_then(|error| string_field(error, "message"))
        })
        .unwrap_or("the Harness reported an error");
    out.push(error(text));
}

/// Tool input for a Codex item: the raw command, or file paths plus change kind.
fn tool_input(kind: &str, item: &Map<String, Value>) -> Option<Value> {
    match kind {
        "command_execution" => {
            string_field(item, "command").map(|command| Value::String(command.to_owned()))
        }
        "file_change" => {
            let changes = item.get("changes").and_then(Value::as_array);
            let changes = changes?;
            let paths = changes
                .iter()
                .filter_map(|change| change.get("path").and_then(Value::as_str))
                .map(str::to_owned)
                .collect();
            let change_kind = changes
                .first()
                .and_then(|change| super::value_field(change, "kind"))
                .unwrap_or("update");
            Some(file_input(paths, change_kind))
        }
        _ => None,
    }
}
