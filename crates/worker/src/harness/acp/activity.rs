//! ACP `session/update` notifications and JSON-RPC responses as Activity.
//!
//! Assistant and reasoning chunks accumulate into one keyed row until a tool call or the
//! prompt's terminal response closes the message. `tool_call` / `tool_call_update` pair by
//! `toolCallId`, with completed states monotonic. JSON-RPC errors become `error` items, and
//! the `session/prompt` response's `stopReason` supplies the final-turn outcome.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use protocol as p;

use crate::activity::time::field_ms;
use crate::activity::{
    bounded, error_event, input_value, lifecycle_event, message_event, reasoning_event,
    string_field, tool_call_event, ActivityEvent, ActivityStatus, RunEndOutcome, RunFacts,
};

/// Keep live reasoning bounded; raw stdout stays in the Task archive.
const THINKING_TEXT_LIMIT: usize = 64 * 1024;

#[derive(Default)]
pub struct AcpParser {
    session_started: bool,
    message_seq: u64,
    current_message: Option<(String, String)>,
    thought_seq: u64,
    current_thought: Option<(String, String)>,
    tools: HashMap<String, ToolState>,
    completed_tools: HashSet<String>,
    unknown: HashMap<String, u64>,
    turn_open: bool,
}

struct ToolState {
    name: String,
    input: Option<Value>,
    status: ActivityStatus,
    output: Option<String>,
    is_error: Option<bool>,
}

impl AcpParser {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    pub(crate) fn push(
        &mut self,
        value: &Value,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(obj) = value.as_object() else {
            return;
        };
        let before = out.len();
        let timestamp = field_ms(obj, "timestampMs").or_else(|| field_ms(obj, "timestamp"));
        match (string_field(obj, "method"), obj.get("id")) {
            (Some(_), Some(_)) => {}
            (Some(method), None) => self.notification(method, obj, facts, out),
            (None, Some(id)) if !id.is_null() => self.response(obj, facts, out),
            _ => {}
        }
        for event in &mut out[before..] {
            if event.timestamp_ms.is_none() {
                event.timestamp_ms = timestamp;
            }
        }
    }

    fn notification(
        &mut self,
        method: &str,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        if method != "session/update" {
            self.unknown_type(method, None, out);
            return;
        }
        let Some(params) = obj.get("params").and_then(Value::as_object) else {
            return;
        };
        if let Some(session) = string_field(params, "sessionId") {
            self.ensure_session(session, facts, out);
        }
        let Some(update) = params.get("update").and_then(Value::as_object) else {
            return;
        };
        let kind = string_field(update, "sessionUpdate").unwrap_or_default();
        match kind {
            "agent_message_chunk" => {
                let Some(text) = update.get("content").and_then(block_text) else {
                    return;
                };
                self.open_turn(facts);
                self.close_thought();
                self.append_message(&text, kind, out);
            }
            "agent_thought_chunk" => {
                let Some(text) = update.get("content").and_then(block_text) else {
                    return;
                };
                self.open_turn(facts);
                self.close_message();
                self.append_thought(&text, kind, out);
            }
            "tool_call" => {
                self.open_turn(facts);
                self.close_message();
                self.close_thought();
                self.tool_call(update, kind, out);
            }
            "tool_call_update" => {
                self.open_turn(facts);
                self.tool_call(update, kind, out);
            }
            "plan" | "available_commands_update" | "current_mode_update" | "user_message_chunk" => {
            }
            other => self.unknown_type("session/update", Some(other), out),
        }
    }

    fn response(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        if let Some(error) = obj.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("ACP error")
                .to_owned();
            let mut event = error_event(message);
            event.source_type = Some("error".to_owned());
            out.push(event);
            if self.turn_open {
                self.finish_turn(RunEndOutcome::Failed, facts, out);
            }
            return;
        }
        let Some(result) = obj.get("result").and_then(Value::as_object) else {
            return;
        };
        if let Some(session) = string_field(result, "sessionId") {
            self.ensure_session(session, facts, out);
        }
        if let Some(model) = result
            .get("models")
            .and_then(Value::as_object)
            .and_then(|models| string_field(models, "currentModelId"))
        {
            facts.model = Some(model.to_owned());
        }
        if let Some(stop) = string_field(result, "stopReason") {
            let outcome = stop_outcome(stop);
            let mut event = lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::End);
            if let p::ActivityData::Lifecycle(data) = &mut event.data {
                data.stop_reason = Some(stop.to_owned());
                if stop == "cancelled" {
                    data.aborted = Some(true);
                }
            }
            event.source_type = Some("session/prompt".to_owned());
            out.push(event);
            if let Some(outcome) = outcome {
                facts.end_outcome = Some(outcome);
            }
            self.turn_open = false;
            self.close_message();
            self.close_thought();
        }
    }

    fn ensure_session(
        &mut self,
        session: &str,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        facts.session_id.get_or_insert_with(|| session.to_owned());
        if !self.session_started {
            self.session_started = true;
            let mut event = lifecycle_event(p::LifecycleScope::Session, p::LifecyclePhase::Start);
            event.source_type = Some("session".to_owned());
            out.push(event);
        }
    }

    fn open_turn(&mut self, facts: &mut RunFacts) {
        if !self.turn_open {
            self.turn_open = true;
            facts.end_outcome = None;
        }
    }

    fn finish_turn(
        &mut self,
        outcome: RunEndOutcome,
        facts: &mut RunFacts,
        out: &mut Vec<ActivityEvent>,
    ) {
        let mut event = lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::End);
        if let p::ActivityData::Lifecycle(data) = &mut event.data {
            data.stop_reason = Some(outcome_token(outcome).to_owned());
            if outcome == RunEndOutcome::Interrupted {
                data.aborted = Some(true);
            }
        }
        event.source_type = Some("session/prompt".to_owned());
        out.push(event);
        facts.end_outcome = Some(outcome);
        self.turn_open = false;
        self.close_message();
        self.close_thought();
    }

    fn append_message(&mut self, chunk: &str, kind: &str, out: &mut Vec<ActivityEvent>) {
        let (key, text) = match &mut self.current_message {
            Some((key, text)) => (key.clone(), {
                text.push_str(chunk);
                text.clone()
            }),
            None => {
                self.message_seq += 1;
                let key = format!("acp-msg-{}", self.message_seq);
                self.current_message = Some((key.clone(), chunk.to_owned()));
                (key, chunk.to_owned())
            }
        };
        let mut event = message_event(Some(key), p::MessageRole::Assistant, text);
        event.source_type = Some("session/update".to_owned());
        event.source_subtype = Some(kind.to_owned());
        out.push(event);
    }

    fn append_thought(&mut self, chunk: &str, kind: &str, out: &mut Vec<ActivityEvent>) {
        let (key, text) = match &mut self.current_thought {
            Some((key, text)) => (key.clone(), {
                text.push_str(chunk);
                text.clone()
            }),
            None => {
                self.thought_seq += 1;
                let key = format!("acp-thought-{}", self.thought_seq);
                self.current_thought = Some((key.clone(), chunk.to_owned()));
                (key, chunk.to_owned())
            }
        };
        let mut event = reasoning_event(
            Some(key),
            p::ReasoningData {
                status: ActivityStatus::Completed,
                text: Some(bounded(text, THINKING_TEXT_LIMIT)),
                display_summary: None,
                duration_ms: None,
                estimated_tokens: None,
            },
        );
        event.source_type = Some("session/update".to_owned());
        event.source_subtype = Some(kind.to_owned());
        out.push(event);
    }

    fn close_message(&mut self) {
        self.current_message = None;
    }

    fn close_thought(&mut self) {
        self.current_thought = None;
    }

    fn tool_call(&mut self, update: &Map<String, Value>, kind: &str, out: &mut Vec<ActivityEvent>) {
        let Some(id) = string_field(update, "toolCallId") else {
            return;
        };
        if self.completed_tools.contains(id) {
            return;
        }
        let status = tool_status(update);
        let is_error = status_is_error(update, status);
        let output = tool_output(update);
        let name = string_field(update, "title")
            .or_else(|| string_field(update, "kind"))
            .map(str::to_owned);
        let input = update.get("rawInput").map(|value| input_value(Some(value)));
        let state = self
            .tools
            .entry(id.to_owned())
            .or_insert_with(|| ToolState {
                name: name.clone().unwrap_or_else(|| "tool".to_owned()),
                input: input.clone().flatten(),
                status: status.unwrap_or(ActivityStatus::Running),
                output: output.clone(),
                is_error,
            });
        if let Some(name) = name {
            state.name = name;
        }
        if let Some(input) = input {
            state.input = input;
        }
        if let Some(status) = status {
            state.status = status;
        }
        if let Some(output) = output {
            state.output = Some(output);
        }
        if is_error.is_some() {
            state.is_error = is_error;
        }
        let state_status = status.unwrap_or(state.status);
        let completed = state_status == ActivityStatus::Completed;
        let event = tool_call_event(
            Some(format!("acp-tool:{id}")),
            p::ToolCallData {
                status: state_status,
                duration_ms: None,
                is_error: state.is_error,
                progress: None,
                name: state.name.clone(),
                input: state.input.clone(),
                output: state.output.clone(),
                truncated: None,
                original_bytes: None,
            },
        );
        let mut event = event;
        event.source_type = Some("session/update".to_owned());
        event.source_subtype = Some(kind.to_owned());
        event.source_id = Some(id.to_owned());
        out.push(event);
        if completed {
            self.completed_tools.insert(id.to_owned());
        }
    }

    fn unknown_type(&mut self, kind: &str, subtype: Option<&str>, out: &mut Vec<ActivityEvent>) {
        let key = format!("acp-unk:{kind}:{}", subtype.unwrap_or("-"));
        let count = self.unknown.entry(key.clone()).or_insert(0);
        *count += 1;
        let mut event =
            ActivityEvent::new(p::ActivityData::Unknown(p::UnknownData { count: *count }));
        event.key = Some(key);
        event.source_type = Some(kind.to_owned());
        event.source_subtype = subtype.map(str::to_owned);
        out.push(event);
    }

    /// An unfinished turn at handling end has no conclusive terminal outcome.
    pub(crate) fn finish(&mut self, facts: &mut RunFacts) {
        if self.turn_open {
            facts.end_outcome = None;
        }
    }
}

fn stop_outcome(stop: &str) -> Option<RunEndOutcome> {
    match stop {
        "end_turn" | "max_tokens" | "max_turn_requests" => Some(RunEndOutcome::Completed),
        "cancelled" => Some(RunEndOutcome::Interrupted),
        "refusal" => Some(RunEndOutcome::Failed),
        _ => None,
    }
}

fn outcome_token(outcome: RunEndOutcome) -> &'static str {
    match outcome {
        RunEndOutcome::Completed => "completed",
        RunEndOutcome::Failed => "failed",
        RunEndOutcome::Interrupted => "interrupted",
    }
}

fn block_text(block: &Value) -> Option<String> {
    let block = block.as_object()?;
    if string_field(block, "type") != Some("text") {
        return None;
    }
    string_field(block, "text")
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
}

/// Text output from ACP tool content, omitting diff bodies and terminal handles.
fn tool_output(update: &Map<String, Value>) -> Option<String> {
    if let Some(text) = update.get("rawOutput").and_then(Value::as_str) {
        if !text.is_empty() {
            return Some(text.to_owned());
        }
    }
    let mut texts = Vec::new();
    collect_text(update.get("content"), &mut texts);
    (!texts.is_empty()).then(|| texts.join("\n"))
}

fn collect_text(value: Option<&Value>, texts: &mut Vec<String>) {
    match value {
        Some(Value::Array(items)) => {
            for item in items {
                collect_text(Some(item), texts);
            }
        }
        Some(Value::Object(obj)) => match string_field(obj, "type") {
            Some("text") => {
                if let Some(text) = string_field(obj, "text") {
                    texts.push(text.to_owned());
                }
            }
            Some("content") => collect_text(obj.get("content"), texts),
            // `diff`, `terminal`, and unknown blocks never project file bodies.
            _ => {}
        },
        _ => {}
    }
}

fn tool_status(update: &Map<String, Value>) -> Option<ActivityStatus> {
    match string_field(update, "status")? {
        "pending" | "in_progress" => Some(ActivityStatus::Running),
        "completed" | "failed" => Some(ActivityStatus::Completed),
        _ => None,
    }
}

fn status_is_error(update: &Map<String, Value>, status: Option<ActivityStatus>) -> Option<bool> {
    match string_field(update, "status")? {
        "failed" => Some(true),
        "completed" if status == Some(ActivityStatus::Completed) => Some(false),
        _ => None,
    }
}
