//! ACP `session/update` notifications and JSON-RPC responses as Activity.
//!
//! Assistant and reasoning chunks accumulate into one bounded keyed row until a tool call or
//! the prompt's terminal response closes the message. `tool_call` / `tool_call_update` pair by
//! `toolCallId`, with completed states monotonic and their retained state released. ACP
//! `session/load` history replay is excluded using the negotiated capability and the prompt
//! terminal boundary; that phase survives checkpoint restore. JSON-RPC errors become `error`
//! items only for an open turn, and the `session/prompt` response's `stopReason` supplies the
//! final-turn outcome; missing or unrecognized terminal evidence never manufactures success.

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use protocol as p;

use super::TextAccum;
use crate::activity::time::field_ms;
use crate::activity::{
    category, error_event, lifecycle_event, message_event, reasoning_event, string_field,
    tool_call_event, ActivityEvent, ActivityStatus, RunEndOutcome, RunFacts,
};

/// Bounded message and reasoning accumulation; raw stdout stays in the Task archive.
const STREAM_TEXT_LIMIT: usize = 64 * 1024;
/// Emit a streaming update at least this far apart so a long chunk stream stays linear.
const STREAM_MIN_STEP: usize = 1024;

#[derive(Default)]
pub struct AcpParser {
    session_started: bool,
    load_session: bool,
    awaiting_load: bool,
    message_seq: u64,
    current_message: Option<StreamAccum>,
    thought_seq: u64,
    current_thought: Option<StreamAccum>,
    tools: HashMap<String, ToolState>,
    completed_tools: HashSet<String>,
    unknown: HashMap<String, u64>,
    turn_open: bool,
}

struct ToolState {
    name: String,
    category: p::ToolCallCategory,
    input: Option<Value>,
    status: ActivityStatus,
    output: Option<String>,
    is_error: Option<bool>,
    started_ms: Option<i64>,
}

struct StreamAccum {
    key: String,
    text: TextAccum,
    emitted_total: usize,
    next_emit: usize,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct StreamSnapshot {
    key: String,
    text: String,
    total: usize,
    emitted_total: usize,
    next_emit: usize,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AcpSnapshot {
    #[serde(default)]
    session_started: bool,
    #[serde(default)]
    load_session: bool,
    #[serde(default)]
    awaiting_load: bool,
    #[serde(default)]
    turn_open: bool,
    #[serde(default)]
    message_seq: u64,
    #[serde(default)]
    thought_seq: u64,
    #[serde(default)]
    message: Option<StreamSnapshot>,
    #[serde(default)]
    thought: Option<StreamSnapshot>,
}

impl StreamAccum {
    fn new(key: String) -> Self {
        Self {
            key,
            text: TextAccum::new(STREAM_TEXT_LIMIT),
            emitted_total: 0,
            next_emit: STREAM_MIN_STEP,
        }
    }

    fn push(&mut self, chunk: &str) -> bool {
        self.text.push(chunk);
        let total = self.text.total();
        if total == self.emitted_total {
            return false;
        }
        self.emitted_total == 0
            || (total <= STREAM_TEXT_LIMIT && total >= self.next_emit)
            || (total >= STREAM_TEXT_LIMIT && self.emitted_total < STREAM_TEXT_LIMIT)
    }

    fn mark_emitted(&mut self) {
        let total = self.text.total();
        self.emitted_total = total;
        self.next_emit = if total >= STREAM_TEXT_LIMIT {
            usize::MAX
        } else {
            total.saturating_add(total.max(STREAM_MIN_STEP))
        };
    }

    fn needs_flush(&self) -> bool {
        self.text.total() != self.emitted_total
    }

    fn snapshot(&self) -> StreamSnapshot {
        StreamSnapshot {
            key: self.key.clone(),
            text: self.text.stored().to_owned(),
            total: self.text.total(),
            emitted_total: self.emitted_total,
            next_emit: self.next_emit,
        }
    }
}

impl AcpParser {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// Bounded parser phase persisted in the Activity checkpoint for replay suppression and
    /// stable streaming keys after restart.
    pub(crate) fn snapshot(&self) -> Value {
        let snapshot = AcpSnapshot {
            session_started: self.session_started,
            load_session: self.load_session,
            awaiting_load: self.awaiting_load,
            turn_open: self.turn_open,
            message_seq: self.message_seq,
            thought_seq: self.thought_seq,
            message: self.current_message.as_ref().map(StreamAccum::snapshot),
            thought: self.current_thought.as_ref().map(StreamAccum::snapshot),
        };
        serde_json::to_value(snapshot).unwrap_or(Value::Null)
    }

    pub(crate) fn restore(&mut self, state: &Value) {
        let Ok(snapshot) = serde_json::from_value::<AcpSnapshot>(state.clone()) else {
            return;
        };
        self.session_started = snapshot.session_started;
        self.load_session = snapshot.load_session;
        self.awaiting_load = snapshot.awaiting_load;
        self.turn_open = snapshot.turn_open;
        self.message_seq = snapshot.message_seq;
        self.thought_seq = snapshot.thought_seq;
        self.current_message = snapshot.message.map(StreamAccum::from_snapshot);
        self.current_thought = snapshot.thought.map(StreamAccum::from_snapshot);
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
            (Some(method), None) => self.notification(method, obj, facts, timestamp, out),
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
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if method != "session/update" {
            if is_ignored_metadata_method(method) {
                return;
            }
            self.unknown_type(method, None, out);
            return;
        }
        let Some(params) = obj.get("params").and_then(Value::as_object) else {
            return;
        };
        let Some(session) = string_field(params, "sessionId") else {
            return;
        };
        match facts.session_id.as_deref() {
            Some(current) if current != session => return,
            Some(_) => {}
            None => return,
        }
        if self.awaiting_load {
            // ACP `session/load` replays complete session history through `session/update`
            // before its response; that history is not this Round's Activity.
            return;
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
                self.close_thought(out);
                self.append_message(&text, kind, out);
            }
            "agent_thought_chunk" => {
                let Some(text) = update.get("content").and_then(block_text) else {
                    return;
                };
                self.open_turn(facts);
                self.close_message(out);
                self.append_thought(&text, kind, out);
            }
            "tool_call" => {
                self.open_turn(facts);
                self.close_message(out);
                self.close_thought(out);
                self.tool_call(update, kind, timestamp, out);
            }
            "tool_call_update" => {
                self.open_turn(facts);
                self.tool_call(update, kind, timestamp, out);
            }
            "plan"
            | "available_commands_update"
            | "current_mode_update"
            | "user_message_chunk"
            | "session_info_update"
            | "usage_update"
            | "_auth/status_update"
            | "auth/status_update"
            | "quota/status_update" => {}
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
            if self.awaiting_load {
                // `session/load` rejection is protocol control; keep the replay gate for the
                // next attempt and never turn it into Activity or a turn outcome.
                return;
            }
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
            if self.load_session && facts.session_id.is_some() {
                self.awaiting_load = true;
            }
            return;
        }
        let Some(result) = obj.get("result").and_then(Value::as_object) else {
            return;
        };
        if let Some(model) = result
            .get("models")
            .and_then(Value::as_object)
            .and_then(|models| string_field(models, "currentModelId"))
        {
            facts.model = Some(model.to_owned());
        }
        if result.contains_key("protocolVersion") {
            self.load_session = result
                .get("agentCapabilities")
                .and_then(Value::as_object)
                .and_then(|capabilities| capabilities.get("loadSession"))
                .and_then(Value::as_bool)
                .unwrap_or(false);
            return;
        }
        if self.awaiting_load {
            // Any successful response while awaiting load is its response, even when it is
            // an empty `{}`; replay ends and the next updates belong to the new prompt.
            if let Some(session) = string_field(result, "sessionId") {
                self.ensure_session(session, facts, out);
            }
            self.awaiting_load = false;
            return;
        }
        if let Some(session) = string_field(result, "sessionId") {
            self.ensure_session(session, facts, out);
            return;
        }
        if let Some(stop) =
            string_field(result, "stopReason").filter(|stop| !stop.trim().is_empty())
        {
            self.terminal(stop, facts, out);
            return;
        }
        if self.turn_open {
            // A started turn received a terminal response without a valid stopReason.
            let mut event = error_event("ACP session/prompt response is missing stopReason");
            event.source_type = Some("error".to_owned());
            out.push(event);
            facts.end_outcome = None;
            self.turn_open = false;
            self.close_message(out);
            self.close_thought(out);
            if self.load_session {
                self.awaiting_load = true;
            }
        }
    }

    fn terminal(&mut self, stop: &str, facts: &mut RunFacts, out: &mut Vec<ActivityEvent>) {
        if let Some(outcome) = stop_outcome(stop) {
            facts.end_outcome = Some(outcome);
        } else {
            facts.end_outcome = None;
        }
        let mut event = lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::End);
        if let p::ActivityData::Lifecycle(data) = &mut event.data {
            data.stop_reason = Some(stop.to_owned());
            if stop == "cancelled" {
                data.aborted = Some(true);
            }
        }
        event.source_type = Some("session/prompt".to_owned());
        out.push(event);
        self.turn_open = false;
        self.close_message(out);
        self.close_thought(out);
        if self.load_session && facts.session_id.is_some() {
            self.awaiting_load = true;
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
        self.close_message(out);
        self.close_thought(out);
    }

    fn append_message(&mut self, chunk: &str, kind: &str, out: &mut Vec<ActivityEvent>) {
        let state = match &mut self.current_message {
            Some(state) => state,
            None => {
                self.message_seq += 1;
                self.current_message =
                    Some(StreamAccum::new(format!("acp-msg-{}", self.message_seq)));
                self.current_message.as_mut().unwrap()
            }
        };
        if !state.push(chunk) {
            return;
        }
        self.emit_message(kind, out);
    }

    fn emit_message(&mut self, kind: &str, out: &mut Vec<ActivityEvent>) {
        let Some(state) = &mut self.current_message else {
            return;
        };
        state.mark_emitted();
        let Some(text) = state.text.preview() else {
            return;
        };
        let mut event = message_event(Some(state.key.clone()), p::MessageRole::Assistant, text);
        event.source_type = Some("session/update".to_owned());
        event.source_subtype = Some(kind.to_owned());
        out.push(event);
    }

    fn append_thought(&mut self, chunk: &str, kind: &str, out: &mut Vec<ActivityEvent>) {
        let state = match &mut self.current_thought {
            Some(state) => state,
            None => {
                self.thought_seq += 1;
                self.current_thought = Some(StreamAccum::new(format!(
                    "acp-thought-{}",
                    self.thought_seq
                )));
                self.current_thought.as_mut().unwrap()
            }
        };
        if !state.push(chunk) {
            return;
        }
        self.emit_thought(kind, out);
    }

    fn emit_thought(&mut self, kind: &str, out: &mut Vec<ActivityEvent>) {
        let Some(state) = &mut self.current_thought else {
            return;
        };
        state.mark_emitted();
        let Some(text) = state.text.preview() else {
            return;
        };
        let mut event = reasoning_event(
            Some(state.key.clone()),
            p::ReasoningData {
                status: ActivityStatus::Completed,
                text: Some(text),
                display_summary: None,
                duration_ms: None,
                estimated_tokens: None,
            },
        );
        event.source_type = Some("session/update".to_owned());
        event.source_subtype = Some(kind.to_owned());
        out.push(event);
    }

    fn close_message(&mut self, out: &mut Vec<ActivityEvent>) {
        if self
            .current_message
            .as_ref()
            .is_some_and(StreamAccum::needs_flush)
        {
            self.emit_message("agent_message_chunk", out);
        }
        self.current_message = None;
    }

    fn close_thought(&mut self, out: &mut Vec<ActivityEvent>) {
        if self
            .current_thought
            .as_ref()
            .is_some_and(StreamAccum::needs_flush)
        {
            self.emit_thought("agent_thought_chunk", out);
        }
        self.current_thought = None;
    }

    fn tool_call(
        &mut self,
        update: &Map<String, Value>,
        kind: &str,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        let Some(id) = string_field(update, "toolCallId") else {
            return;
        };
        if self.completed_tools.contains(id) {
            return;
        }
        let status = tool_status(update);
        let is_error = status_is_error(update, status);
        let output = tool_output(update);
        let tool_kind = string_field(update, "kind");
        let title = string_field(update, "title");
        let name = title.or(tool_kind).map(str::to_owned);
        let derived_category = tool_kind
            .and_then(category::from_acp_kind)
            .or_else(|| classification_name(update, title).map(category::from_name));
        let input = update
            .get("rawInput")
            .and_then(|value| safe_input(tool_kind, value));
        let state = self
            .tools
            .entry(id.to_owned())
            .or_insert_with(|| ToolState {
                name: name.clone().unwrap_or_else(|| "tool".to_owned()),
                category: derived_category.unwrap_or(p::ToolCallCategory::Other),
                input: input.clone(),
                status: status.unwrap_or(ActivityStatus::Running),
                output: output.clone(),
                is_error,
                started_ms: (kind == "tool_call" && status != Some(ActivityStatus::Completed))
                    .then_some(timestamp)
                    .flatten(),
            });
        if let Some(name) = name {
            state.name = name;
        }
        if let Some(category) = derived_category {
            if category != p::ToolCallCategory::Other
                || state.category == p::ToolCallCategory::Other
            {
                state.category = category;
            }
        }
        if let Some(input) = input {
            state.input = Some(input);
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
        let started_ms = state.started_ms;
        let duration_ms = completed
            .then(|| crate::activity::elapsed_ms(started_ms, timestamp))
            .flatten();
        let mut event = tool_call_event(
            Some(format!("acp-tool:{id}")),
            p::ToolCallData {
                status: state_status,
                duration_ms,
                is_error: state.is_error,
                progress: None,
                name: state.name.clone(),
                category: Some(state.category),
                input: state.input.clone(),
                output: state.output.clone(),
                truncated: None,
                original_bytes: None,
            },
        );
        event.source_type = Some("session/update".to_owned());
        event.source_subtype = Some(kind.to_owned());
        event.source_id = Some(id.to_owned());
        out.push(event);
        if completed {
            self.completed_tools.insert(id.to_owned());
            self.tools.remove(id);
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

impl StreamAccum {
    fn from_snapshot(snapshot: StreamSnapshot) -> Self {
        let mut stored = snapshot.text;
        let limit = STREAM_TEXT_LIMIT;
        if stored.len() > limit {
            let mut end = limit;
            while end > 0 && !stored.is_char_boundary(end) {
                end -= 1;
            }
            stored.truncate(end);
        }
        Self {
            key: snapshot.key,
            text: TextAccum::restore(stored, snapshot.total, limit),
            emitted_total: snapshot.emitted_total,
            next_emit: snapshot.next_emit,
        }
    }
}

fn is_ignored_metadata_method(method: &str) -> bool {
    matches!(
        method,
        "_auth/status_update" | "auth/status_update" | "quota/status_update"
    )
}

/// Classify a tool call when its explicit `kind` is absent or generic. Goose supplies the
/// tool name under `_meta.goose.toolCall.toolName` and prefixes its title with the tool
/// name followed by `" · "`.
fn classification_name<'a>(
    update: &'a Map<String, Value>,
    title: Option<&'a str>,
) -> Option<&'a str> {
    goose_tool_name(update).or_else(|| {
        let title = title?;
        title
            .split_once(" · ")
            .map(|(prefix, _)| prefix.trim())
            .filter(|prefix| !prefix.is_empty())
            .or(Some(title))
    })
}

fn goose_tool_name(update: &Map<String, Value>) -> Option<&str> {
    update
        .get("_meta")?
        .get("goose")?
        .get("toolCall")?
        .get("toolName")?
        .as_str()
        .map(str::trim)
        .filter(|name| !name.is_empty())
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

/// Safe ACP tool input projection: only allowlisted fields by tool kind, recursively
/// stripping file bodies and patch text. Non-object `rawInput` is never projected.
fn safe_input(kind: Option<&str>, raw: &Value) -> Option<Value> {
    let Value::Object(object) = raw else {
        return None;
    };
    let keys: &[&str] = match kind {
        Some("execute") => &[
            "command",
            "args",
            "argv",
            "cwd",
            "timeout",
            "timeoutMs",
            "shell",
        ],
        Some("edit" | "delete" | "move") => &[
            "path",
            "filePath",
            "file_path",
            "paths",
            "files",
            "uri",
            "url",
            "mode",
        ],
        Some("read" | "search") => &[
            "path",
            "filePath",
            "file_path",
            "paths",
            "files",
            "pattern",
            "query",
            "glob",
            "url",
            "uri",
            "line",
            "offset",
            "limit",
        ],
        _ => &[
            "command",
            "args",
            "argv",
            "cwd",
            "path",
            "filePath",
            "file_path",
            "paths",
            "files",
            "pattern",
            "query",
            "glob",
            "url",
            "uri",
            "line",
            "offset",
            "limit",
            "timeout",
            "timeoutMs",
            "title",
            "name",
            "mode",
            "shell",
            "description",
        ],
    };
    let projected = project_object(object, keys, 0);
    (!projected.is_empty()).then_some(Value::Object(projected))
}

fn project_object(object: &Map<String, Value>, keys: &[&str], depth: usize) -> Map<String, Value> {
    let mut out = Map::new();
    if depth >= 4 {
        return out;
    }
    for (key, value) in object {
        if !keys.contains(&key.as_str()) {
            continue;
        }
        if let Some(value) = project_value(value, keys, depth + 1) {
            out.insert(key.clone(), value);
        }
    }
    out
}

fn project_value(value: &Value, keys: &[&str], depth: usize) -> Option<Value> {
    match value {
        Value::Object(object) => {
            let projected = project_object(object, keys, depth);
            Some(Value::Object(projected))
        }
        Value::Array(items) => {
            let projected: Vec<Value> = items
                .iter()
                .filter_map(|item| match item {
                    Value::Object(_) | Value::Array(_) => project_value(item, keys, depth),
                    Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(item.clone()),
                    Value::Null => None,
                })
                .collect();
            Some(Value::Array(projected))
        }
        Value::String(_) | Value::Number(_) | Value::Bool(_) => Some(value.clone()),
        Value::Null => None,
    }
}

/// Text output from ACP tool content, omitting diff bodies and terminal handles. When a
/// structured `content` exists, only its text blocks are used; raw output never bypasses
/// that filter.
fn tool_output(update: &Map<String, Value>) -> Option<String> {
    if let Some(content) = update.get("content").filter(|value| !value.is_null()) {
        let mut texts = Vec::new();
        collect_text(Some(content), &mut texts);
        return (!texts.is_empty()).then(|| texts.join("\n"));
    }
    let text = update.get("rawOutput").and_then(Value::as_str)?;
    (!text.is_empty()).then(|| text.to_owned())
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn completed_tool_retains_only_its_terminal_id() {
        let mut parser = AcpParser::new();
        let mut facts = RunFacts::default();
        let mut out = Vec::new();
        for record in [
            json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}),
            json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}),
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Bash",
                    "status":"in_progress","rawInput":{"command":"one"}}}}),
        ] {
            parser.push(&record, &mut facts, &mut out);
        }
        assert_eq!(parser.tools.len(), 1);
        parser.push(
            &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                    "status":"completed","rawOutput":"done"}}}),
            &mut facts,
            &mut out,
        );
        assert!(parser.tools.is_empty(), "terminal tool state is released");
        assert!(parser.completed_tools.contains("t1"));
        let late = {
            let mut out = Vec::new();
            parser.push(
                &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                    "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                        "status":"in_progress"}}}),
                &mut facts,
                &mut out,
            );
            out
        };
        assert!(late.is_empty(), "a completed tool never reopens");
    }

    #[test]
    fn safe_input_keeps_only_allowed_scalar_fields() {
        let projected = safe_input(
            Some("execute"),
            &json!({"command":"ls","args":["-la"],"content":"SECRET","env":{"TOKEN":"x"}}),
        )
        .unwrap();
        assert_eq!(projected, json!({"command":"ls","args":["-la"]}));
        assert_eq!(safe_input(Some("edit"), &json!("SECRET patch")), None);
    }
}
