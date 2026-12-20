//! The shared Activity contract: typed events, the tailer's sequencing and checkpoint state,
//! and the helpers a Harness parser builds items with. Harness-specific parsing lives under
//! `crate::harness::<kind>::activity`; this module owns only what is common and never
//! dispatches on a Harness kind itself.
//!
//! Each parser emits [`ActivityEvent`]s. An event with a correlation `key` updates one
//! logical item: the first observation of a key assigns its `seq`, and later observations
//! reuse it. The tailer owns `seq` assignment and restart state; the parsers own Harness
//! native fields and correlation keys.

use serde_json::{Map, Value};

pub use protocol::{ActivityStatus, RunEndOutcome};

use crate::HarnessKind;

pub(crate) mod category;
pub(crate) mod tail;
pub(crate) mod time;

/// One Round's accumulated completed tool-call observations: observed duration sum,
/// completed call count, and completed error count. Unknown durations contribute nothing;
/// the caller clamps the duration to the Round's observed duration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RoundToolMetrics {
    pub duration_ms: u64,
    pub call_count: u64,
    pub error_count: u64,
}

impl RoundToolMetrics {
    /// Clamp the observed duration sum to the settled Round's duration, so concurrent or
    /// overlapping tool calls never attribute more than the Round itself.
    pub fn clamp_duration_to(self, round_duration_ms: u64) -> Self {
        Self {
            duration_ms: self.duration_ms.min(round_duration_ms),
            ..self
        }
    }
}

/// Nonnegative source-time difference in milliseconds, when both endpoints are known.
pub(crate) fn elapsed_ms(start: Option<i64>, end: Option<i64>) -> Option<u64> {
    let (Some(start), Some(end)) = (start, end) else {
        return None;
    };
    (end >= start).then(|| u64::try_from(end - start).unwrap_or(u64::MAX))
}

/// One normalized observation from a Harness stream, before `seq` assignment.
///
/// `key` scopes a logical item within the run and its parent context; observations with the
/// same key update the same item. A keyless event is always an independent item.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityEvent {
    pub key: Option<String>,
    pub data: protocol::ActivityData,
    /// Lifecycle status used to pair starts with completions; `None` for one-shot kinds.
    pub status: Option<ActivityStatus>,
    pub source_type: Option<String>,
    pub source_subtype: Option<String>,
    pub source_id: Option<String>,
    /// The correlation key of a logical parent event; resolved to `parentSeq` by the tailer.
    pub parent_key: Option<String>,
    pub timestamp_ms: Option<i64>,
}

impl ActivityEvent {
    /// An event whose status comes from its typed payload.
    pub(crate) fn new(data: protocol::ActivityData) -> Self {
        Self {
            key: None,
            status: event_status(&data),
            data,
            source_type: None,
            source_subtype: None,
            source_id: None,
            parent_key: None,
            timestamp_ms: None,
        }
    }
}

/// The lifecycle status carried by a payload, if it has one.
fn event_status(data: &protocol::ActivityData) -> Option<ActivityStatus> {
    use protocol::ActivityData;
    Some(match data {
        ActivityData::Message(data) => data.status,
        ActivityData::Reasoning(data) => data.status,
        ActivityData::ToolCall(data) => data.status,
        ActivityData::BackgroundTask(data) => data.status,
        _ => return None,
    })
}

/// Run facts read from the Harness output; observational only.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunFacts {
    pub model: Option<String>,
    pub session_id: Option<String>,
    /// Latest observed native turn, for attributing deltas after restart.
    pub turn_id: Option<String>,
    /// How the final native turn that ran ended; `None` until a turn's terminal record is
    /// observed (and again when a later turn opens).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_outcome: Option<RunEndOutcome>,
}

/// The per-Harness parser that consumes one native stdout stream.
pub enum Inner {
    Claude(crate::harness::claude::activity::ClaudeParser),
    Codex(crate::harness::codex::activity::CodexParser),
    Pi(crate::harness::pi::activity::PiParser),
    Acp(crate::harness::acp::activity::AcpParser),
}

/// Incremental parser for one Harness stream. Feed it one line at a time; it returns the
/// events that line produced and accumulates run facts as they become known.
///
/// `Inner` construction is the only kind-aware step, and it lives in `crate::harness`.
fn parser_for(kind: crate::harness::HarnessKind) -> Inner {
    match kind {
        crate::harness::HarnessKind::Claude => {
            Inner::Claude(crate::harness::claude::activity::ClaudeParser::new())
        }
        crate::harness::HarnessKind::Codex => {
            Inner::Codex(crate::harness::codex::activity::CodexParser::new())
        }
        crate::harness::HarnessKind::Pi => Inner::Pi(crate::harness::pi::activity::PiParser::new()),
        crate::harness::HarnessKind::Acp => {
            Inner::Acp(crate::harness::acp::activity::AcpParser::new())
        }
    }
}

pub struct ActivityParser {
    facts: RunFacts,
    inner: Inner,
}

impl ActivityParser {
    pub fn new(kind: HarnessKind) -> Self {
        Self::from_facts(kind, RunFacts::default(), false)
    }

    /// A parser resuming from persisted run facts after a Worker restart.
    ///
    /// Restores only the attribution state the checkpoint carries: the persisted current
    /// native turn and run facts. An unfinished current turn remains active, so a late start
    /// for an older turn stays out of Activity; missing or unknown turn-scoped observations
    /// stay ungrouped until the active turn completes and a new one is registered. No counter
    /// is reset and no event is replayed.
    pub fn restored(kind: HarnessKind, facts: RunFacts) -> Self {
        Self::restored_with(kind, facts, None)
    }

    /// Restore persisted parser phase in addition to the run facts. Currently only ACP
    /// carries phase (load-replay gate and bounded stream identity); other Harnesses ignore it.
    pub fn restored_with(kind: HarnessKind, facts: RunFacts, state: Option<&Value>) -> Self {
        let mut parser = Self::from_facts(kind, facts, true);
        if let (Inner::Acp(inner), Some(state)) = (&mut parser.inner, state) {
            inner.restore(state);
        }
        parser
    }

    /// Parser phase to persist in the Activity checkpoint, when the parser needs it.
    pub fn state(&self) -> Option<Value> {
        match &self.inner {
            Inner::Acp(inner) => Some(inner.snapshot()),
            _ => None,
        }
    }

    fn from_facts(kind: HarnessKind, facts: RunFacts, restored: bool) -> Self {
        let mut parser = Self {
            facts,
            inner: parser_for(kind),
        };
        if restored {
            let current_turn = parser.facts.turn_id.clone();
            let active = parser.facts.end_outcome.is_none();
            if let Inner::Codex(inner) = &mut parser.inner {
                inner.restore(current_turn.as_deref(), active);
            }
        }
        parser
    }

    /// Parse one line. Unparsable or non-object lines produce nothing and never panic.
    pub fn push_line(&mut self, line: &str) -> Vec<ActivityEvent> {
        let Some(value) = parse_line(line) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        match &mut self.inner {
            Inner::Claude(parser) => parser.push(&value, &mut self.facts, &mut out),
            Inner::Codex(parser) => parser.push(&value, &mut self.facts, &mut out),
            Inner::Pi(parser) => parser.push(&value, &mut self.facts, &mut out),
            Inner::Acp(parser) => parser.push(&value, &mut self.facts, &mut out),
        }
        // Bare per-LLM-step Turn start/end pairs carry no lifecycle state change; keep the
        // timeline round-level without inflating `task_activity`. Substantive boundaries
        // (Session, Agent, settled, or abnormal/aborted/retrying Turn ends) remain.
        out.retain(|event| !event.data.is_plain_step_boundary());
        out
    }

    /// Settle the final-turn outcome once the stream has ended. Call after the last line.
    ///
    /// An outcome is conclusive only when the **last turn that ran** produced its terminal
    /// record. A still-open final turn (cancel, kill, truncation) clears any earlier turn's
    /// outcome: an earlier `completed` must not be inherited by an inconclusive later turn.
    pub fn finish(&mut self) {
        match &mut self.inner {
            Inner::Claude(parser) => parser.finish(&mut self.facts),
            Inner::Codex(parser) => parser.finish(&mut self.facts),
            Inner::Pi(parser) => parser.finish(&mut self.facts),
            Inner::Acp(parser) => parser.finish(&mut self.facts),
        }
    }

    /// Run facts observed so far.
    pub fn facts(&self) -> &RunFacts {
        &self.facts
    }
}

/// Parse a JSONL line, requiring a JSON object. Blank and malformed lines are `None`.
fn parse_line(line: &str) -> Option<Value> {
    let line = line.trim();
    if line.is_empty() {
        return None;
    }
    let value: Value = serde_json::from_str(line).ok()?;
    value.is_object().then_some(value)
}

/// String field of a JSON object.
pub(crate) fn string_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

/// String field of a JSON value; non-objects yield `None`.
pub(crate) fn value_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Content blocks of a `user`/`assistant` record whose `message.content` is either an array of
/// typed blocks or a bare string (a replayed user message).
pub(crate) fn content_blocks(obj: &Map<String, Value>) -> Option<Vec<Value>> {
    let content = obj.get("message")?.as_object()?.get("content")?;
    match content {
        Value::Array(blocks) => Some(blocks.clone()),
        Value::String(text) => Some(vec![serde_json::json!({ "type": "text", "text": text })]),
        _ => None,
    }
}

/// Unsigned integer field of a JSON object.
pub(crate) fn u64_field(obj: &Map<String, Value>, key: &str) -> Option<u64> {
    obj.get(key).and_then(Value::as_u64)
}

/// Boolean field of a JSON object.
pub(crate) fn bool_field(obj: &Map<String, Value>, key: &str) -> Option<bool> {
    obj.get(key).and_then(Value::as_bool)
}

/// Flatten a tool result that is either a string or an array of `{ "type": "text", "text" }`.
pub(crate) fn text_content(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(blocks) => {
            let texts: Vec<&str> = blocks
                .iter()
                .filter_map(|block| block.get("text").and_then(Value::as_str))
                .collect();
            (!texts.is_empty()).then(|| texts.join("\n"))
        }
        _ => None,
    }
}

/// First present string among several aliases.
pub(crate) fn first_string(obj: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter()
        .find_map(|key| string_field(obj, key).map(str::to_owned))
}

/// First present integer among several aliases.
pub(crate) fn first_u64(obj: &Map<String, Value>, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|key| u64_field(obj, key))
}

// ---------------------------------------------------------------------------
// Event constructors shared by the Harness parsers.
// ---------------------------------------------------------------------------

pub(crate) fn lifecycle_event(
    scope: protocol::LifecycleScope,
    phase: protocol::LifecyclePhase,
) -> ActivityEvent {
    ActivityEvent::new(protocol::ActivityData::Lifecycle(protocol::LifecycleData {
        scope,
        phase,
        stop_reason: None,
        will_retry: None,
        aborted: None,
    }))
}

pub(crate) fn message_event(
    key: Option<String>,
    role: protocol::MessageRole,
    text: String,
) -> ActivityEvent {
    let mut event = ActivityEvent::new(protocol::ActivityData::Message(protocol::MessageData {
        role,
        status: ActivityStatus::Completed,
        text,
        is_synthetic: None,
    }));
    event.key = key;
    event
}

pub(crate) fn reasoning_event(
    key: Option<String>,
    mut data: protocol::ReasoningData,
) -> ActivityEvent {
    data.bound_text();
    let mut event = ActivityEvent::new(protocol::ActivityData::Reasoning(data));
    event.key = key;
    event
}

/// One `unknown` event with its key and native source identity already attached.
pub(crate) fn unknown_event(
    key: String,
    count: u64,
    source_type: &str,
    source_subtype: Option<&str>,
) -> ActivityEvent {
    let mut event = ActivityEvent::new(protocol::ActivityData::Unknown(protocol::UnknownData {
        count,
    }));
    event.key = Some(key);
    event.source_type = Some(source_type.to_owned());
    event.source_subtype = source_subtype.map(str::to_owned);
    event
}

/// Accumulate an unknown native type/subtype under `key` and build its event.
pub(crate) fn record_unknown(
    unknown: &mut std::collections::HashMap<String, u64>,
    key: String,
    source_type: &str,
    source_subtype: Option<&str>,
) -> ActivityEvent {
    let count = {
        let count = unknown.entry(key.clone()).or_insert(0);
        *count += 1;
        *count
    };
    unknown_event(key, count, source_type, source_subtype)
}

pub(crate) fn error_event(text: impl Into<String>) -> ActivityEvent {
    ActivityEvent::new(protocol::ActivityData::Error(protocol::ErrorData {
        text: text.into(),
        code: None,
    }))
}

pub(crate) fn notification_event(data: protocol::NotificationData) -> ActivityEvent {
    ActivityEvent::new(protocol::ActivityData::Notification(data))
}

/// A command item. `output` is the combined stream when separate ones are unavailable.
/// The output preview is bounded here at Worker emission; the Hub repeats the guardrail
/// before persistence so an older or buggy Worker cannot bypass it.
pub(crate) fn tool_call_event(
    key: Option<String>,
    mut data: protocol::ToolCallData,
) -> ActivityEvent {
    data.bound_output_preview();
    let mut event = ActivityEvent::new(protocol::ActivityData::ToolCall(data));
    event.key = key;
    event
}

pub(crate) fn background_task_event(
    key: Option<String>,
    data: protocol::BackgroundTaskData,
) -> ActivityEvent {
    let mut event = ActivityEvent::new(protocol::ActivityData::BackgroundTask(data));
    event.key = key;
    event
}

// ---------------------------------------------------------------------------
// Small tool-input helpers.
// ---------------------------------------------------------------------------

/// Tool input reduced to a JSON value for the wire, or `None` when absent/null.
pub(crate) fn input_value(value: Option<&Value>) -> Option<Value> {
    let value = value.filter(|v| !v.is_null())?;
    if let Some(fields) = value.as_object() {
        let mut fields = fields.clone();
        for key in [
            "content",
            "old_string",
            "new_string",
            "oldText",
            "newText",
            "edits",
            "patch",
            "diff",
        ] {
            fields.remove(key);
        }
        Some(Value::Object(fields))
    } else {
        Some(value.clone())
    }
}

/// One bounded string: truncate at a UTF-8 boundary and append an explicit marker.
///
/// The marker is included inside `limit`, so the stored value never exceeds the documented
/// maximum even though the marker reports how many source bytes were dropped.
pub(crate) fn bounded(text: String, limit: usize) -> String {
    if text.len() <= limit {
        return text;
    }
    // Reserve the widest marker this value could need; the actual omitted count is no
    // larger, so the final marker never exceeds the reservation.
    let marker_reserve = format!("…[truncated {} bytes]", text.len());
    let mut end = limit.saturating_sub(marker_reserve.len()).min(text.len());
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    let omitted = text.len() - end;
    format!("{}…[truncated {omitted} bytes]", &text[..end])
}
