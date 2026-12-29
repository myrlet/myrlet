use serde_json::{Map, Value};

use protocol as p;

use super::CodexParser;
use crate::activity::{
    bounded, error_event, message_event, reasoning_event, string_field, text_content,
    tool_call_event, unknown_event, ActivityEvent, ActivityStatus,
};

mod tools;
use tools::{is_tool_item, project_tool};

const MAX_TOOL_PROGRESS_BYTES: usize = 1024;

/// Upper bound on one emitted Activity message snapshot.
const MAX_SNAPSHOT_BYTES: usize = 64 * 1024;
/// Accumulated text up to this size emits a running snapshot on every delta: small messages
/// stay responsive and the copy is cheap.
const SNAPSHOT_SMALL_BYTES: usize = 4 * 1024;
/// Past the small-message bound, a running snapshot is emitted only when the accumulated
/// text crosses a multiple of this step instead of cloning the growing string on every
/// delta. Sequence assignment collapses deltas onto one item anyway.
const SNAPSHOT_STEP_BYTES: usize = 4 * 1024;

/// Whether a running snapshot should be emitted when the accumulated text grows from
/// `before` to `after` bytes. Once the text is past [`MAX_SNAPSHOT_BYTES`] every running
/// snapshot would be truncated, so only the completion carries further content.
fn should_emit_snapshot(before: usize, after: usize) -> bool {
    after <= SNAPSHOT_SMALL_BYTES
        || (before <= MAX_SNAPSHOT_BYTES
            && (after > MAX_SNAPSHOT_BYTES
                || before / SNAPSHOT_STEP_BYTES != after / SNAPSHOT_STEP_BYTES))
}

impl CodexParser {
    pub(super) fn append_agent_delta(
        &mut self,
        item_id: &str,
        delta: &str,
        out: &mut Vec<ActivityEvent>,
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
        // Accumulate in the stored item so a later delta sees the whole text; the stored
        // text stays complete. Only emit (and clone) a snapshot at the small-message bound,
        // when the text crosses a threshold step, or on completion. The emitted snapshot is
        // bounded when it exceeds the Activity text limit.
        let before = data.text.len();
        data.text.push_str(delta);
        data.status = ActivityStatus::Running;
        event.status = Some(ActivityStatus::Running);
        if !should_emit_snapshot(before, data.text.len()) {
            return;
        }
        let mut snapshot = event.clone();
        if let p::ActivityData::Message(data) = &mut snapshot.data {
            data.text = bounded(std::mem::take(&mut data.text), MAX_SNAPSHOT_BYTES);
        }
        out.push(snapshot);
    }

    pub(super) fn push_tool_progress(
        &mut self,
        item_id: &str,
        message: &str,
        out: &mut Vec<ActivityEvent>,
    ) {
        let key = format!("codex:{item_id}");
        let Some(event) = self.started.get_mut(&key) else {
            return;
        };
        let p::ActivityData::ToolCall(data) = &mut event.data else {
            return;
        };
        if event.status != Some(ActivityStatus::Running) {
            return;
        }
        data.status = ActivityStatus::Running;
        data.progress = Some(bounded(message.to_owned(), MAX_TOOL_PROGRESS_BYTES));
        out.push(event.clone());
    }

    pub(super) fn push_item(
        &mut self,
        item: &Value,
        completed: bool,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(item) = item.as_object() else {
            return;
        };
        let (Some(id), Some(kind)) = (string_field(item, "id"), string_field(item, "type")) else {
            return;
        };
        let key = format!("codex:{id}");
        let key_for_pending = key.clone();
        let previous_timestamp = self.started.get(&key).and_then(|event| event.timestamp_ms);
        let timestamp_ms = crate::activity::time::field_ms(item, "startedAtMs")
            .or(previous_timestamp)
            .or_else(|| crate::activity::time::field_ms(item, "completedAtMs"));
        let is_tool = is_tool_item(kind);
        if is_tool && self.terminal.contains(&key) {
            return;
        }
        // A completion-only tool observation normally remains visible, but once the terminal
        // window is full an unknown id may belong to an evicted terminal tool. Do not let
        // that correlation-only completion recreate or reopen an already-terminal item.
        if is_tool && completed && !self.started.contains_key(&key) && self.terminal.at_capacity() {
            return;
        }
        let reported_status = string_field(item, "status");
        let reported_terminal = matches!(
            reported_status,
            Some("completed" | "failed" | "declined" | "interrupted")
        );
        let terminal = completed || reported_terminal;
        let status = if terminal {
            ActivityStatus::Completed
        } else {
            ActivityStatus::Running
        };

        if !is_tool && !matches!(kind, "userMessage" | "agentMessage" | "reasoning" | "error") {
            if !is_ignored_item(kind) {
                self.unknown_item(kind, id, status, timestamp_ms, out);
            }
            return;
        }

        // A user message is a one-shot snapshot, not a lifecycle item: it is projected once at
        // its first observation. The first genuine input is the echoed startup prompt, which is
        // not an Activity item; every later one is.
        if kind == "userMessage" {
            if self.suppressed_item.as_deref() == Some(id) || self.seen_user_items.contains(id) {
                return;
            }
            self.user_messages += 1;
            if self.user_messages == 1 {
                self.suppressed_item = Some(id.to_owned());
                return;
            }
            self.seen_user_items.remember(id.to_owned());
        }

        let fallback = if terminal {
            self.started.remove(&key)
        } else {
            None
        };

        let mut event = match kind {
            "userMessage" => {
                let text = item
                    .get("content")
                    .filter(|value| value.is_array())
                    .and_then(text_content)
                    .or_else(|| message_text(&fallback))
                    .unwrap_or_default();
                // message_event defaults to completed, even on the first observation.
                message_event(Some(key), p::MessageRole::User, text)
            }
            "agentMessage" => {
                let text = string_field(item, "text")
                    .filter(|text| !text.is_empty())
                    .map(str::to_owned)
                    .or_else(|| message_text(&fallback))
                    .unwrap_or_default();
                let mut event = message_event(Some(key), p::MessageRole::Assistant, text);
                if let p::ActivityData::Message(data) = &mut event.data {
                    data.status = status;
                }
                event.status = Some(status);
                event
            }
            "reasoning" => {
                let display = reasoning_summary_text(item)
                    .or_else(|| reasoning_summary(&fallback))
                    .filter(|text| !text.trim().is_empty())
                    .map(|text| bounded(text, 4096));
                let Some(display) = display else {
                    return;
                };
                reasoning_event(
                    Some(key),
                    p::ReasoningData {
                        status,
                        text: None,
                        display_summary: Some(display),
                        duration_ms: None,
                        estimated_tokens: None,
                    },
                )
            }
            "error" => {
                let text = string_field(item, "message")
                    .map(str::to_owned)
                    .unwrap_or_else(|| "the Harness reported an error".to_owned());
                error_event(text)
            }
            _ => tool_call_event(
                Some(key),
                project_tool(kind, item, status, completed, &fallback, previous_timestamp),
            ),
        };
        event.timestamp_ms = timestamp_ms;
        event.source_type = Some(kind.to_owned());
        event.source_id = Some(id.to_owned());
        if terminal {
            if is_tool {
                self.terminal.remember(key_for_pending);
            }
        } else {
            self.started.insert(key_for_pending, event.clone());
        }
        out.push(event);
    }

    fn unknown_item(
        &mut self,
        kind: &str,
        id: &str,
        status: ActivityStatus,
        timestamp_ms: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let seen_key = format!("{kind}:{id}");
        let count = if !self.unknown_seen.contains(&seen_key) {
            self.unknown_seen.remember(seen_key);
            let count = self.unknown.entry(kind.to_owned()).or_insert(0);
            *count += 1;
            *count
        } else {
            *self.unknown.get(kind).unwrap_or(&1)
        };
        let mut event = unknown_event(format!("unk:{kind}:{id}"), count, kind, None);
        event.timestamp_ms = timestamp_ms;
        event.source_id = Some(id.to_owned());
        // An unknown item that is still in flight stays open until its completion.
        event.status = if status == ActivityStatus::Running {
            Some(ActivityStatus::Running)
        } else {
            None
        };
        // `ActivityData::Unknown` has no status field; the event-level status tracks pairing.
        out.push(event);
    }
}

/// Known Codex item kinds that carry stream/UI state rather than Activity.
fn is_ignored_item(kind: &str) -> bool {
    matches!(
        kind,
        "hookPrompt"
            | "plan"
            | "subAgentActivity"
            | "imageView"
            | "sleep"
            | "enteredReviewMode"
            | "exitedReviewMode"
            | "contextCompaction"
    )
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
    let texts: Vec<&str> = texts
        .into_iter()
        .filter(|text| !text.trim().is_empty())
        .collect();
    (!texts.is_empty()).then(|| texts.join("\n"))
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::RunFacts;
    use crate::harness::codex::activity::CodexParser;

    fn parse(records: &[Value]) -> Vec<ActivityEvent> {
        let mut parser = CodexParser::new();
        let mut facts = RunFacts::default();
        let mut out = Vec::new();
        for record in records {
            parser.push(record, &mut facts, &mut out);
        }
        out
    }

    fn started() -> Value {
        serde_json::json!({"method":"item/started","params":{"item":{"id":"m1","type":"agentMessage","text":""},"threadId":"th","turnId":"tu"}})
    }

    fn delta(text: &str) -> Value {
        serde_json::json!({"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":text,"threadId":"th","turnId":"tu"}})
    }

    fn completed(text: &str) -> Value {
        serde_json::json!({"method":"item/completed","params":{"item":{"id":"m1","type":"agentMessage","text":text},"threadId":"th","turnId":"tu"}})
    }

    fn assistant_messages(events: &[ActivityEvent]) -> Vec<(String, ActivityStatus)> {
        events
            .iter()
            .filter_map(|event| match &event.data {
                p::ActivityData::Message(data) if data.role == p::MessageRole::Assistant => {
                    Some((data.text.clone(), data.status))
                }
                _ => None,
            })
            .collect()
    }

    /// Small messages keep emitting a running snapshot per delta, and the completion keeps
    /// the complete text.
    #[test]
    fn small_agent_message_deltas_still_emit_running_snapshots() {
        let events = parse(&[
            started(),
            delta("Hel"),
            delta("lo, "),
            delta("world"),
            completed("Hello, world"),
        ]);
        let texts: Vec<_> = assistant_messages(&events)
            .into_iter()
            .map(|(text, _)| text)
            .collect();
        assert_eq!(
            texts,
            vec!["", "Hel", "Hello, ", "Hello, world", "Hello, world"]
        );
    }

    /// A long burst of deltas past the snapshot bound does not clone and emit the whole
    /// accumulated string on every delta; snapshots stay bounded and the final completion
    /// still carries every byte in order.
    #[test]
    fn long_delta_streams_emit_bounded_snapshots_and_keep_the_full_completion() {
        let piece = "x".repeat(2048);
        let mut records = vec![started()];
        for _ in 0..100 {
            records.push(delta(&piece));
        }
        let full = piece.repeat(100);
        records.push(completed(&full));

        let events = parse(&records);
        let messages = assistant_messages(&events);
        let running: Vec<_> = messages
            .iter()
            .filter(|(_, status)| *status == ActivityStatus::Running)
            .collect();
        assert!(
            running.len() <= 24,
            "a 100-delta stream must not emit a snapshot per delta: {} snapshots",
            running.len()
        );
        assert!(
            running
                .iter()
                .all(|(text, _)| text.len() <= MAX_SNAPSHOT_BYTES),
            "every running snapshot stays within the Activity text bound"
        );
        assert!(
            running.iter().any(|(text, _)| text.contains("[truncated")),
            "a snapshot past the bound is marked truncated"
        );
        let (final_text, final_status) = messages.last().expect("completed message");
        assert_eq!(*final_status, ActivityStatus::Completed);
        assert_eq!(
            *final_text, full,
            "the completion carries the full accumulated text"
        );
    }

    /// Past the Activity text bound, further deltas are accumulated but no additional
    /// truncated running snapshot is emitted; the completion still carries the full text.
    #[test]
    fn deltas_past_the_text_bound_do_not_emit_more_running_snapshots() {
        let big = "a".repeat(MAX_SNAPSHOT_BYTES + 1024);
        let mut records = vec![started(), delta(&big)];
        for _ in 0..50 {
            records.push(delta("b"));
        }
        let full = format!("{big}{}", "b".repeat(50));
        records.push(completed(&full));

        let events = parse(&records);
        let messages = assistant_messages(&events);
        let running_count = messages
            .iter()
            .filter(|(_, status)| *status == ActivityStatus::Running)
            .count();
        // The empty `item/started` row plus the single crossing snapshot.
        assert_eq!(
            running_count, 2,
            "no running snapshot is emitted past the bound"
        );
        let (final_text, final_status) = messages.last().expect("completed message");
        assert_eq!(*final_status, ActivityStatus::Completed);
        assert_eq!(*final_text, full);
    }

    #[test]
    fn early_terminal_status_gates_web_and_image_output_but_allows_dynamic_output() {
        let events = parse(
            &["webSearch", "imageGeneration", "dynamicToolCall"].map(|kind| {
                serde_json::json!({"method":"item/started","params":{"item":{
                    "id":kind, "type":kind, "status":"completed",
                    "output":"generic", "contentItems":"dynamic"
                }}})
            }),
        );
        assert_eq!(events.len(), 3);
        for (event, expected) in events.iter().zip([None, None, Some("dynamic")]) {
            let p::ActivityData::ToolCall(data) = &event.data else {
                panic!("expected tool")
            };
            assert_eq!(data.status, ActivityStatus::Completed);
            assert_eq!(data.output.as_deref(), expected);
        }
    }
}
