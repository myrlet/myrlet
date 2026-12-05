//! Codex `exec --json` events.
//!
//! `thread.started` identifies the session, `turn.started`/`turn.completed` delimit a turn with
//! usage on completion, and item observations pair by `item.id`. `agent_message`, `reasoning`,
//! `command_execution`, `file_change` and `error` map to their typed rows; a nonzero command
//! exit stays on that command. A completed-only item is still valid. Codex never emits a model.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use myrlet_protocol as p;

use super::file_stats::{self, PatchStat};
use super::{
    error_event, first_string, first_u64, input_value, lifecycle_event, message_event,
    reasoning_event, string_field, text_content, tool_call_event, u64_field, ActivityEvent,
    ActivityStatus, Projected, RunFacts, Usage,
};

#[derive(Default)]
pub(crate) struct CodexParser {
    started: HashMap<String, ActivityEvent>,
    turn_usage_applied: bool,
    session_started: bool,
    unknown: HashMap<String, u64>,
    unknown_seen: HashSet<String>,
    usage: Usage,
    last_message: Option<String>,
}

impl CodexParser {
    pub(crate) fn push(&mut self, value: &Value, facts: &mut RunFacts, out: &mut Vec<Projected>) {
        let Some(obj) = value.as_object() else {
            return;
        };
        match string_field(obj, "type") {
            Some("thread.started") => {
                if let Some(thread) = string_field(obj, "thread_id") {
                    facts.session_id = Some(thread.to_owned());
                }
                if !self.session_started {
                    self.session_started = true;
                    out.push(Projected::Item(lifecycle_event(
                        p::LifecycleScope::Session,
                        p::LifecyclePhase::Start,
                    )));
                }
            }
            Some("turn.started") => {
                self.turn_usage_applied = false;
                out.push(Projected::Item(lifecycle_event(
                    p::LifecycleScope::Turn,
                    p::LifecyclePhase::Start,
                )));
            }
            Some("turn.completed") => {
                self.apply_usage(obj, facts);
                out.push(Projected::Item(lifecycle_event(
                    p::LifecycleScope::Turn,
                    p::LifecyclePhase::End,
                )));
            }
            Some("item.started") => self.push_item(obj, false, out),
            Some("item.completed") => self.push_item(obj, true, out),
            Some("turn.failed") => {
                out.push(Projected::Item(error_event(error_text(obj))));
            }
            Some("error") | Some("stream_error") => {
                out.push(Projected::Item(error_event(error_text(obj))));
            }
            Some(other) => self.unknown_type(other, string_field(obj, "subtype"), out),
            None => {}
        }
    }

    fn apply_usage(&mut self, obj: &Map<String, Value>, facts: &mut RunFacts) {
        if self.turn_usage_applied {
            return;
        }
        self.turn_usage_applied = true;
        let Some(usage) = obj.get("usage").and_then(Value::as_object) else {
            return;
        };
        let input = u64_field(usage, "input_tokens");
        let cached = u64_field(usage, "cached_input_tokens");
        let turn = Usage {
            // `inputTokens` always means non-cached input.
            input_tokens: input.map(|total| total.saturating_sub(cached.unwrap_or(0))),
            output_tokens: u64_field(usage, "output_tokens"),
            cache_read_tokens: cached,
            cache_write_tokens: u64_field(usage, "cache_write_input_tokens"),
            reasoning_tokens: u64_field(usage, "reasoning_output_tokens"),
        };
        self.usage.accumulate(&turn);
        facts.usage = self.usage;
    }

    fn push_item(&mut self, obj: &Map<String, Value>, completed: bool, out: &mut Vec<Projected>) {
        let Some(item) = obj.get("item").and_then(Value::as_object) else {
            return;
        };
        let (Some(id), Some(kind)) = (string_field(item, "id"), string_field(item, "type")) else {
            return;
        };
        let key = format!("codex:{id}");
        let key_for_pending = key.clone();
        let status = if completed {
            ActivityStatus::Completed
        } else {
            ActivityStatus::Running
        };

        if kind == "unknown" || !is_known_item(kind) {
            self.unknown_item(kind, id, status, out);
            return;
        }

        let fallback = if completed {
            self.started.remove(&key)
        } else {
            None
        };
        let event = match kind {
            "agent_message" => {
                let text = string_field(item, "text")
                    .map(str::to_owned)
                    .or_else(|| message_text(&fallback))
                    .unwrap_or_default();
                if completed && !text.is_empty() {
                    self.last_message = Some(text.clone());
                }
                let mut event = message_event(Some(key), p::MessageRole::Assistant, text);
                if let p::ActivityData::Message(data) = &mut event.data {
                    data.status = status;
                }
                event.status = Some(status);
                event
            }
            "reasoning" => {
                let display = first_string(item, &["displaySummary", "display_summary", "summary"])
                    .or_else(|| reasoning_summary(&fallback));
                let duration = first_u64(item, &["durationMs", "duration_ms"]);
                reasoning_event(
                    Some(key),
                    p::ReasoningData {
                        status,
                        display_summary: display,
                        duration_ms: duration,
                        estimated_tokens: first_u64(item, &["estimatedTokens", "estimated_tokens"]),
                    },
                )
            }
            "command_execution" => {
                let command = string_field(item, "command")
                    .map(str::to_owned)
                    .or_else(|| command_text(&fallback))
                    .unwrap_or_default();
                let exit_code = item.get("exit_code").and_then(Value::as_i64);
                let output = string_field(item, "aggregated_output")
                    .map(str::to_owned)
                    .or_else(|| command_output(&fallback));
                let is_error = exit_code.map(|code| code != 0);
                super::command_event(
                    Some(key),
                    command,
                    status,
                    output,
                    is_error,
                    exit_code,
                    None,
                )
            }
            "file_change" => {
                let files = file_changes(item, completed);
                super::file_change_event(
                    Some(key),
                    p::FileChangeData {
                        status,
                        duration_ms: None,
                        is_error: None,
                        progress: None,
                        files,
                    },
                )
            }
            "error" => {
                let text = string_field(item, "message")
                    .map(str::to_owned)
                    .unwrap_or_else(|| "the Harness reported an error".to_owned());
                error_event(text)
            }
            "mcp_tool_call" => {
                let name = first_string(item, &["tool", "name"])
                    .unwrap_or_else(|| "mcp_tool_call".to_owned());
                generic_tool(Some(key), name, item, status, completed)
            }
            "web_search" => {
                generic_tool(Some(key), "web_search".to_owned(), item, status, completed)
            }
            _ => unreachable!("known item kinds are matched"),
        };
        if !completed {
            self.started.insert(key_for_pending, event.clone());
        }
        let mut event = event;
        event.source_type = Some(kind.to_owned());
        event.source_id = Some(id.to_owned());
        out.push(Projected::Item(event));
    }

    fn unknown_item(
        &mut self,
        kind: &str,
        id: &str,
        status: ActivityStatus,
        out: &mut Vec<Projected>,
    ) {
        let seen_key = format!("{kind}:{id}");
        let count = if self.unknown_seen.insert(seen_key) {
            let count = self.unknown.entry(kind.to_owned()).or_insert(0);
            *count += 1;
            *count
        } else {
            *self.unknown.get(kind).unwrap_or(&1)
        };
        let mut event = ActivityEvent::new(
            p::ActivityKind::Unknown,
            p::ActivityData::Unknown(p::UnknownData { count }),
        );
        event.key = Some(format!("unk:{kind}:{id}"));
        event.source_type = Some(kind.to_owned());
        event.source_id = Some(id.to_owned());
        // An unknown item that is still in flight stays open until its completion.
        event.status = if status == ActivityStatus::Running {
            Some(ActivityStatus::Running)
        } else {
            None
        };
        // `ActivityData::Unknown` has no status field; the event-level status tracks pairing.
        out.push(Projected::Item(event));
    }

    fn unknown_type(&mut self, kind: &str, subtype: Option<&str>, out: &mut Vec<Projected>) {
        let key = format!("unk:{kind}:{}", subtype.unwrap_or("-"));
        let count = self.unknown.entry(key.clone()).or_insert(0);
        *count += 1;
        let mut event = ActivityEvent::new(
            p::ActivityKind::Unknown,
            p::ActivityData::Unknown(p::UnknownData { count: *count }),
        );
        event.key = Some(key);
        event.source_type = Some(kind.to_owned());
        event.source_subtype = subtype.map(str::to_owned);
        out.push(Projected::Item(event));
    }

    /// Emit the Summary (the last agent message) once the stream ends.
    pub(crate) fn finish(&mut self, out: &mut Vec<Projected>) {
        if let Some(text) = self.last_message.take() {
            out.push(super::summary(text));
        }
    }
}

fn is_known_item(kind: &str) -> bool {
    matches!(
        kind,
        "agent_message"
            | "reasoning"
            | "command_execution"
            | "file_change"
            | "error"
            | "mcp_tool_call"
            | "web_search"
    )
}

fn generic_tool(
    key: Option<String>,
    name: String,
    item: &Map<String, Value>,
    status: ActivityStatus,
    completed: bool,
) -> ActivityEvent {
    let input = item
        .get("arguments")
        .or_else(|| item.get("input"))
        .and_then(|value| input_value(Some(value)));
    let output = if completed {
        item.get("result").and_then(text_content).or_else(|| {
            item.get("output")
                .and_then(Value::as_str)
                .map(str::to_owned)
        })
    } else {
        None
    };
    tool_call_event(
        key,
        p::ToolCallData {
            status,
            duration_ms: None,
            is_error: item.get("is_error").and_then(Value::as_bool),
            progress: None,
            name,
            input,
            output,
        },
    )
}

/// Per-file entries for a Codex `file_change`, with counts only from complete patches.
fn file_changes(item: &Map<String, Value>, completed: bool) -> Vec<p::FileChange> {
    let Some(changes) = item.get("changes").and_then(Value::as_array) else {
        return Vec::new();
    };
    changes
        .iter()
        .filter_map(|change| {
            let change = change.as_object()?;
            let path = string_field(change, "path")?.to_owned();
            let action = match string_field(change, "kind").unwrap_or("update") {
                "add" | "create" => p::FileAction::Create,
                "delete" | "remove" => p::FileAction::Delete,
                "rename" | "move" => p::FileAction::Rename,
                "update" | "modify" | "edit" => p::FileAction::Modify,
                _ => p::FileAction::Unknown,
            };
            let old_path = first_string(change, &["old_path", "oldPath", "from"]);
            let counts = if completed {
                complete_patch_counts(change, &path)
            } else {
                None
            };
            Some(file_stats::file_change(path, action, old_path, counts))
        })
        .collect()
}

/// A change may embed a unified diff; count it only when the whole patch is present.
fn complete_patch_counts(change: &Map<String, Value>, path: &str) -> Option<(u64, u64)> {
    // Codex does not guarantee a full patch in the structured item, so only an explicit
    // `diff`/`unified_diff` field is evidence. Otherwise the counts stay unknown.
    let patch = first_string(change, &["diff", "unified_diff", "unifiedDiff"])?;
    let stats: Vec<PatchStat> = file_stats::patch_file_counts(&patch);
    stats
        .into_iter()
        .find(|stat| stat.path == path)
        .map(|stat| (stat.added, stat.deleted))
}

fn error_text(obj: &Map<String, Value>) -> String {
    string_field(obj, "message")
        .map(str::to_owned)
        .or_else(|| obj.get("error").and_then(Value::as_str).map(str::to_owned))
        .or_else(|| {
            obj.get("error")
                .and_then(Value::as_object)
                .and_then(|error| string_field(error, "message"))
                .map(str::to_owned)
        })
        .unwrap_or_else(|| "the Harness reported an error".to_owned())
}

fn message_text(event: &Option<ActivityEvent>) -> Option<String> {
    match event.as_ref()?.data {
        p::ActivityData::Message(ref data) => Some(data.text.clone()),
        _ => None,
    }
}

fn reasoning_summary(event: &Option<ActivityEvent>) -> Option<String> {
    match event.as_ref()?.data {
        p::ActivityData::Reasoning(ref data) => data.display_summary.clone(),
        _ => None,
    }
}

fn command_text(event: &Option<ActivityEvent>) -> Option<String> {
    match event.as_ref()?.data {
        p::ActivityData::Command(ref data) => Some(data.command.clone()),
        _ => None,
    }
}

fn command_output(event: &Option<ActivityEvent>) -> Option<String> {
    match event.as_ref()?.data {
        p::ActivityData::Command(ref data) => data.output.clone(),
        _ => None,
    }
}
