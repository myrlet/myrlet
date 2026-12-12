use serde_json::{Map, Value};

use protocol as p;

use super::CodexParser;
use crate::activity::{
    bounded, command_event, error_event, file_change_event, first_string, input_value,
    message_event, reasoning_event, string_field, text_content, tool_call_event, ActivityEvent,
    ActivityStatus, Projected,
};
use crate::harness::file_stats;

impl CodexParser {
    pub(super) fn append_agent_delta(
        &mut self,
        item_id: &str,
        delta: &str,
        out: &mut Vec<Projected>,
    ) {
        if delta.is_empty() {
            return;
        }
        let key = format!("codex:{}", item_id);
        let Some(event) = self.started.get_mut(&key) else {
            return;
        };
        // A delta only applies to a live agent message. A delta naming some other item kind,
        // or an item this parser never started, is ignored: it must not mutate that item's
        // status or emit a snapshot.
        let p::ActivityData::Message(data) = &mut event.data else {
            return;
        };
        // Accumulate in the stored item so a later delta sees the whole text, and copy it
        // once for the snapshot. The stored text stays complete; only the emitted snapshot
        // is bounded when it exceeds the Activity text limit.
        data.text.push_str(delta);
        data.status = ActivityStatus::Running;
        event.status = Some(ActivityStatus::Running);
        let mut snapshot = event.clone();
        if let p::ActivityData::Message(data) = &mut snapshot.data {
            data.text = bounded(std::mem::take(&mut data.text), 64 * 1024);
        }
        out.push(Projected::Item(snapshot));
    }

    pub(super) fn push_item(&mut self, item: &Value, completed: bool, out: &mut Vec<Projected>) {
        let Some(item) = item.as_object() else {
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

        if !is_known_item(kind) {
            self.unknown_item(kind, id, status, out);
            return;
        }

        // A user message is a one-shot snapshot, not a lifecycle item: it is projected once at
        // its first observation. The first genuine input is the echoed startup prompt, which is
        // not an Activity item; every later one is.
        if kind == "userMessage" {
            if self.suppressed_items.contains(id) || !self.seen_user_items.insert(id.to_owned()) {
                return;
            }
            self.user_messages += 1;
            if self.user_messages == 1 {
                self.suppressed_items.insert(id.to_owned());
                return;
            }
        }

        let fallback = if completed {
            self.started.remove(&key)
        } else {
            None
        };
        let event = match kind {
            "userMessage" => {
                let text = user_message_text(item).or_else(|| message_text(&fallback));
                let text = text.unwrap_or_default();
                // A user message is already complete at its first observation.
                let mut event = message_event(Some(key), p::MessageRole::User, text);
                if let p::ActivityData::Message(data) = &mut event.data {
                    data.status = ActivityStatus::Completed;
                }
                event.status = Some(ActivityStatus::Completed);
                event
            }
            "agentMessage" => {
                let text = string_field(item, "text")
                    .map(str::to_owned)
                    .filter(|text| !text.is_empty())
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
                let display = reasoning_summary_text(item).or_else(|| reasoning_summary(&fallback));
                reasoning_event(
                    Some(key),
                    p::ReasoningData {
                        status,
                        text: None,
                        display_summary: display.map(|text| bounded(text, 4096)),
                        duration_ms: None,
                        estimated_tokens: None,
                    },
                )
            }
            "commandExecution" => {
                let command = string_field(item, "command")
                    .map(str::to_owned)
                    .or_else(|| command_text(&fallback))
                    .unwrap_or_default();
                let exit_code = item.get("exitCode").and_then(Value::as_i64);
                let output = string_field(item, "aggregatedOutput")
                    .map(str::to_owned)
                    .or_else(|| command_output(&fallback));
                let is_error = exit_code.map(|code| code != 0);
                command_event(
                    Some(key),
                    command,
                    status,
                    output,
                    is_error,
                    exit_code,
                    item.get("durationMs").and_then(Value::as_u64),
                )
            }
            "fileChange" => {
                let files = file_changes(item, completed);
                file_change_event(
                    Some(key),
                    p::FileChangeData {
                        status,
                        duration_ms: item.get("durationMs").and_then(Value::as_u64),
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
            "mcpToolCall" => {
                let name = first_string(item, &["tool", "name"])
                    .unwrap_or_else(|| "mcp_tool_call".to_owned());
                let name = match string_field(item, "server") {
                    Some(server) => format!("{server}/{name}"),
                    None => name,
                };
                generic_tool(Some(key), name, item, status, completed)
            }
            "webSearch" => {
                let name = first_string(item, &["query"])
                    .map(|query| format!("web_search: {query}"))
                    .unwrap_or_else(|| "web_search".to_owned());
                generic_tool(Some(key), name, item, status, completed)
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
        let count = if self.unknown_seen.insert(seen_key, 1).is_none() {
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
}

/// Item types the parser understands, in the wire's camelCase vocabulary.
fn is_known_item(kind: &str) -> bool {
    matches!(
        kind,
        "userMessage"
            | "agentMessage"
            | "reasoning"
            | "commandExecution"
            | "fileChange"
            | "error"
            | "mcpToolCall"
            | "webSearch"
    )
}

fn user_message_text(item: &Map<String, Value>) -> Option<String> {
    let content = item.get("content").and_then(Value::as_array)?;
    let texts: Vec<&str> = content
        .iter()
        .filter_map(|part| part.get("text").and_then(Value::as_str))
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
}

/// The provider-designated display summary of a Codex `reasoning` item.
///
/// The app-server `ThreadItem` carries `summary: Array<string>`, while earlier captures use
/// the core form `[{ "type": "summary_text", "text": "…" }]`. Both are the provider's own
/// summary. `content`, when present, is verbatim reasoning and is never projected.
fn reasoning_summary_text(item: &Map<String, Value>) -> Option<String> {
    let summary = item.get("summary")?;
    let texts: Vec<&str> = match summary {
        Value::String(text) => vec![text.as_str()],
        Value::Array(parts) => parts
            .iter()
            .filter_map(|part| match part {
                Value::String(text) => Some(text.as_str()),
                Value::Object(_) => part.get("text").and_then(Value::as_str),
                _ => None,
            })
            .collect(),
        _ => return None,
    };
    let texts: Vec<&str> = texts.into_iter().filter(|text| !text.is_empty()).collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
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
            duration_ms: item.get("durationMs").and_then(Value::as_u64),
            is_error: item.get("is_error").and_then(Value::as_bool),
            progress: None,
            name,
            input,
            output,
        },
    )
}

/// Per-file entries for a Codex `fileChange`, with counts only from complete patches.
fn file_changes(item: &Map<String, Value>, completed: bool) -> Vec<p::FileChange> {
    let Some(changes) = item.get("changes").and_then(Value::as_array) else {
        return Vec::new();
    };
    changes
        .iter()
        .filter_map(|change| {
            let change = change.as_object()?;
            let path = string_field(change, "path")?.to_owned();
            let kind = change.get("kind").and_then(Value::as_object);
            let action = match kind
                .and_then(|kind| string_field(kind, "type"))
                .unwrap_or("update")
            {
                "add" | "create" => p::FileAction::Create,
                "delete" | "remove" => p::FileAction::Delete,
                "rename" | "move" => p::FileAction::Rename,
                "update" | "modify" | "edit" => p::FileAction::Modify,
                _ => p::FileAction::Unknown,
            };
            let old_path = kind.and_then(|kind| first_string(kind, &["move_path", "movePath"]));
            let counts = if completed {
                complete_patch_counts(change, &path)
            } else {
                None
            };
            Some(file_stats::file_change(path, action, old_path, counts))
        })
        .collect()
}

/// A change may embed a per-file unified diff; count it only when the hunk body is present.
fn complete_patch_counts(change: &Map<String, Value>, path: &str) -> Option<(u64, u64)> {
    // Count only an explicit `diff` field as evidence. Otherwise the counts stay unknown.
    let patch = first_string(change, &["diff", "unified_diff", "unifiedDiff"])?;
    // Codex emits hunk-only diffs (no file headers); the path is the item's own `path`.
    // A diff that does carry headers is attributed per file, so only accept a matching one.
    let stats = file_stats::patch_file_counts(&patch);
    if let Some(stat) = stats.into_iter().find(|stat| stat.path == path) {
        return Some((stat.added, stat.deleted));
    }
    Some(file_stats::hunk_body_counts(&patch))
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
