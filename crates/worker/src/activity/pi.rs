//! Pi `-p --mode json` events.
//!
//! Tool starts/ends pair `tool_execution_start` and `tool_execution_end` by `toolCallId`.
//! Assistant text arrives on `message_end`; the last assistant text is the Summary, emitted
//! once the stream ends. Usage is summed over assistant `message_end` events. Streaming
//! `message_update` deltas are coalesced into the final message row; `tool_execution_update`
//! progress remains only in the raw archive and never creates or updates an Activity row.

use serde_json::{Map, Value};

use super::{
    completed, error, file_input, message, running, string_field, summary, text_content, u64_field,
    Activity, Pending, RunFacts, Usage,
};

#[derive(Default)]
pub(crate) struct PiParser {
    pending: Pending,
    last_text: Option<String>,
    usage: Usage,
}

impl PiParser {
    pub(crate) fn push(&mut self, value: &Value, facts: &mut RunFacts, out: &mut Vec<Activity>) {
        let Some(obj) = value.as_object() else {
            return;
        };
        match string_field(obj, "type") {
            Some("session") => {
                if let Some(id) = string_field(obj, "id") {
                    facts.session_id = Some(id.to_owned());
                }
            }
            Some("message_end") => self.push_message_end(obj, facts, out),
            Some("tool_execution_start") => self.push_start(obj, out),
            Some("tool_execution_end") => self.push_end(obj, out),
            // Streaming deltas are coalesced into the final message row. Tool progress
            // remains only in the raw archive; neither creates one Activity row per chunk.
            Some("message_update") | Some("tool_execution_update") => {}
            _ => {}
        }
    }

    fn push_message_end(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<Activity>,
    ) {
        let Some(event) = obj.get("message").and_then(Value::as_object) else {
            return;
        };
        if string_field(event, "role") != Some("assistant") {
            return;
        }
        if let Some(model) = string_field(event, "model") {
            facts.model = Some(model.to_owned());
        }
        if let Some(usage) = event.get("usage").and_then(Value::as_object) {
            absorb_usage(&mut self.usage, usage);
            facts.usage = self.usage;
        }
        if string_field(event, "stopReason") == Some("error") {
            let detail =
                string_field(event, "rawStopReason").unwrap_or("the Harness reported an error");
            out.push(error(detail));
        }
        let Some(blocks) = event.get("content").and_then(Value::as_array) else {
            return;
        };
        for block in blocks {
            let Some(block) = block.as_object() else {
                continue;
            };
            if string_field(block, "type") != Some("text") {
                continue;
            }
            if let Some(text) = string_field(block, "text") {
                self.last_text = Some(text.to_owned());
                out.push(message(text));
            }
        }
    }

    fn push_start(&mut self, obj: &Map<String, Value>, out: &mut Vec<Activity>) {
        let (Some(id), Some(name)) = (
            string_field(obj, "toolCallId"),
            string_field(obj, "toolName"),
        ) else {
            return;
        };
        let input = normalize_input(name, obj.get("args"));
        self.pending
            .insert(id.to_owned(), (name.to_owned(), input.clone()));
        out.push(running(id.to_owned(), name.to_owned(), input));
    }

    fn push_end(&mut self, obj: &Map<String, Value>, out: &mut Vec<Activity>) {
        let Some(id) = string_field(obj, "toolCallId") else {
            return;
        };
        let Some((name, input)) = self.pending.remove(id) else {
            return;
        };
        let result = obj.get("result");
        let output = result
            .and_then(|result| result.get("content"))
            .and_then(text_content);
        let is_error = obj.get("isError").and_then(Value::as_bool);
        out.push(completed(id.to_owned(), name, input, output, is_error));
    }

    /// Emit the Summary (last assistant text) once the stream ends.
    pub(crate) fn finish(&mut self, out: &mut Vec<Activity>) {
        if let Some(text) = self.last_text.take() {
            out.push(summary(text));
        }
    }
}

/// Add one assistant message's usage into `current`. Values Pi does not emit stay `None`;
/// a key absent from every message stays `None`.
fn absorb_usage(current: &mut Usage, usage: &Map<String, Value>) {
    let add = |value: &mut Option<u64>, key: &str| {
        if let Some(amount) = u64_field(usage, key) {
            *value = Some(value.unwrap_or(0) + amount);
        }
    };
    add(&mut current.input_tokens, "input");
    add(&mut current.output_tokens, "output");
    add(&mut current.cache_read_tokens, "cacheRead");
    add(&mut current.cache_write_tokens, "cacheWrite");
}

/// Reduce a file-modifying tool input to its path(s) and a change kind, discarding content.
fn normalize_input(name: &str, args: Option<&Value>) -> Value {
    let Some(args) = args else {
        return Value::Null;
    };
    if name != "edit" && name != "write" {
        return args.clone();
    }
    let paths = args
        .get("path")
        .and_then(Value::as_str)
        .map(|path| vec![path.to_owned()])
        .unwrap_or_default();
    file_input(paths, name)
}
