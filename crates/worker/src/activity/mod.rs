//! The shared Activity contract: typed events, the tailer's sequencing and checkpoint state,
//! and the helpers a Harness parser builds items with. Harness-specific parsing lives under
//! `crate::harness::<kind>::activity`; this module owns only what is common and never
//! dispatches on a Harness kind itself.
//!
//! Each parser emits [`ActivityEvent`]s. An event with a correlation `key` updates one
//! logical item: the first observation of a key assigns its `seq`, and later observations
//! reuse it. The tailer owns `seq` assignment and restart state; the parsers own Harness
//! field mapping, correlation keys, and evidence-based facts such as file line counts.

use std::collections::HashMap;

use serde_json::{Map, Value};

pub use protocol::{ActivityStatus, RunEndOutcome, Usage};

use crate::HarnessKind;

pub(crate) mod tail;

/// One normalized observation from a Harness stream, before `seq` assignment.
///
/// `key` scopes a logical item within the run and its parent context; observations with the
/// same key update the same item. A keyless event is always an independent item.
#[derive(Debug, Clone, PartialEq)]
pub struct ActivityEvent {
    pub key: Option<String>,
    pub kind: protocol::ActivityKind,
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

/// What one parsed line produced: a timeline item or the Harness Summary.
///
/// `ActivityEvent` is deliberately not boxed: these values are short-lived per-line results,
/// and boxing would add one allocation per observation without changing their lifetime.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq)]
pub enum Projected {
    Item(ActivityEvent),
    Summary(String),
}

impl ActivityEvent {
    /// An event whose status comes from its typed payload.
    pub(crate) fn new(kind: protocol::ActivityKind, data: protocol::ActivityData) -> Self {
        Self {
            key: None,
            kind,
            status: event_status(&data),
            data,
            source_type: None,
            source_subtype: None,
            source_id: None,
            parent_key: None,
            timestamp_ms: None,
        }
    }

    /// Mark the item incomplete, preserving every other observed field.
    pub(crate) fn into_incomplete(mut self) -> Self {
        match &mut self.data {
            protocol::ActivityData::Message(data) => data.status = ActivityStatus::Incomplete,
            protocol::ActivityData::Reasoning(data) => data.status = ActivityStatus::Incomplete,
            protocol::ActivityData::Command(data) => data.status = ActivityStatus::Incomplete,
            protocol::ActivityData::FileRead(data) => data.status = ActivityStatus::Incomplete,
            protocol::ActivityData::FileChange(data) => data.status = ActivityStatus::Incomplete,
            protocol::ActivityData::ToolCall(data) => data.status = ActivityStatus::Incomplete,
            protocol::ActivityData::BackgroundTask(data) => {
                data.status = ActivityStatus::Incomplete
            }
            _ => {}
        }
        self.status = Some(ActivityStatus::Incomplete);
        self
    }
}

/// The lifecycle status carried by a payload, if it has one.
fn event_status(data: &protocol::ActivityData) -> Option<ActivityStatus> {
    use protocol::ActivityData;
    Some(match data {
        ActivityData::Message(data) => data.status,
        ActivityData::Reasoning(data) => data.status,
        ActivityData::Command(data) => data.status,
        ActivityData::FileRead(data) => data.status,
        ActivityData::FileChange(data) => data.status,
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
    pub usage: Usage,
    /// How the final native turn that ran ended; `None` until a turn's terminal record is
    /// observed (and again when a later turn opens). Persisted so a restarted Worker replays
    /// the same observation instead of guessing
    /// (`harness-integration.md#run-record-and-execution-outcome`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_outcome: Option<RunEndOutcome>,
}

/// The per-Harness parser that consumes one native stdout stream.
pub enum Inner {
    Claude(crate::harness::claude::activity::ClaudeParser),
    Codex(crate::harness::codex::activity::CodexParser),
    Pi(crate::harness::pi::activity::PiParser),
}

/// Incremental parser for one Harness stream. Feed it one line at a time; it returns the
/// events that line produced and accumulates run facts as they become known.
///
/// `Inner` construction is the only kind-aware step, and it lives in `crate::harness`.
pub struct ActivityParser {
    facts: RunFacts,
    inner: Inner,
}

impl ActivityParser {
    pub fn new(kind: HarnessKind) -> Self {
        Self::with_facts(kind, RunFacts::default())
    }

    /// A parser resuming from persisted run facts.
    ///
    /// Each parser keeps its own running usage total seeded from `facts.usage`, so a delta
    /// observed after a restart adds to the persisted total instead of replacing it. A full
    /// replay of the accepted prefix starts from a fresh parser instead (see
    /// [`tail::ActivityTailer::absorb_accepted`]), which recomputes the same total once.
    pub fn with_facts(kind: HarnessKind, facts: RunFacts) -> Self {
        let inner = (kind.harness().events.parser)(facts.usage);
        Self { facts, inner }
    }

    /// Parse one line. Unparsable or non-object lines produce nothing and never panic.
    pub fn push_line(&mut self, line: &str) -> Vec<Projected> {
        let Some(value) = parse_line(line) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        match &mut self.inner {
            Inner::Claude(parser) => parser.push(&value, &mut self.facts, &mut out),
            Inner::Codex(parser) => parser.push(&value, &mut self.facts, &mut out),
            Inner::Pi(parser) => parser.push(&value, &mut self.facts, &mut out),
        }
        out
    }

    /// Flush items only known once the stream has ended (for Harnesses whose Summary is their
    /// last assistant text) and settle the final-turn outcome. Call after the last line.
    ///
    /// An outcome is conclusive only when the **last turn that ran** produced its terminal
    /// record. A still-open final turn (cancel, kill, truncation) clears any earlier turn's
    /// outcome: an earlier `completed` must not be inherited by an inconclusive later turn.
    pub fn finish(&mut self) -> Vec<Projected> {
        let mut out = Vec::new();
        match &mut self.inner {
            Inner::Claude(parser) => parser.finish(&mut self.facts, &mut out),
            Inner::Codex(parser) => parser.finish(&mut self.facts, &mut out),
            Inner::Pi(parser) => parser.finish(&mut self.facts, &mut out),
        }
        out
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
    ActivityEvent::new(
        protocol::ActivityKind::Lifecycle,
        protocol::ActivityData::Lifecycle(protocol::LifecycleData {
            scope,
            phase,
            stop_reason: None,
            will_retry: None,
            aborted: None,
        }),
    )
}

pub(crate) fn message_event(
    key: Option<String>,
    role: protocol::MessageRole,
    text: String,
) -> ActivityEvent {
    let mut event = ActivityEvent::new(
        protocol::ActivityKind::Message,
        protocol::ActivityData::Message(protocol::MessageData {
            role,
            status: ActivityStatus::Completed,
            text,
            is_synthetic: None,
        }),
    );
    event.key = key;
    event
}

pub(crate) fn reasoning_event(key: Option<String>, data: protocol::ReasoningData) -> ActivityEvent {
    let mut event = ActivityEvent::new(
        protocol::ActivityKind::Reasoning,
        protocol::ActivityData::Reasoning(data),
    );
    event.key = key;
    event
}

pub(crate) fn error_event(text: impl Into<String>) -> ActivityEvent {
    ActivityEvent::new(
        protocol::ActivityKind::Error,
        protocol::ActivityData::Error(protocol::ErrorData {
            text: text.into(),
            code: None,
        }),
    )
}

pub(crate) fn notification_event(data: protocol::NotificationData) -> ActivityEvent {
    ActivityEvent::new(
        protocol::ActivityKind::Notification,
        protocol::ActivityData::Notification(data),
    )
}

pub(crate) fn summary(text: impl Into<String>) -> Projected {
    Projected::Summary(text.into())
}

/// A command item. `output` is the combined stream when separate ones are unavailable.
pub(crate) fn command_event(
    key: Option<String>,
    command: String,
    status: ActivityStatus,
    output: Option<String>,
    is_error: Option<bool>,
    exit_code: Option<i64>,
    duration_ms: Option<u64>,
) -> ActivityEvent {
    let mut event = ActivityEvent::new(
        protocol::ActivityKind::Command,
        protocol::ActivityData::Command(protocol::CommandData {
            status,
            duration_ms,
            is_error,
            progress: None,
            command,
            stdout: None,
            stderr: None,
            output,
            exit_code,
        }),
    );
    event.key = key;
    event
}

pub(crate) fn file_read_event(key: Option<String>, data: protocol::FileReadData) -> ActivityEvent {
    let mut event = ActivityEvent::new(
        protocol::ActivityKind::FileRead,
        protocol::ActivityData::FileRead(data),
    );
    event.key = key;
    event
}

pub(crate) fn file_change_event(
    key: Option<String>,
    data: protocol::FileChangeData,
) -> ActivityEvent {
    let mut event = ActivityEvent::new(
        protocol::ActivityKind::FileChange,
        protocol::ActivityData::FileChange(data),
    );
    event.key = key;
    event
}

pub(crate) fn tool_call_event(key: Option<String>, data: protocol::ToolCallData) -> ActivityEvent {
    let mut event = ActivityEvent::new(
        protocol::ActivityKind::ToolCall,
        protocol::ActivityData::ToolCall(data),
    );
    event.key = key;
    event
}

pub(crate) fn background_task_event(
    key: Option<String>,
    data: protocol::BackgroundTaskData,
) -> ActivityEvent {
    let mut event = ActivityEvent::new(
        protocol::ActivityKind::BackgroundTask,
        protocol::ActivityData::BackgroundTask(data),
    );
    event.key = key;
    event
}

// ---------------------------------------------------------------------------
// Small tool-input helpers.
// ---------------------------------------------------------------------------

/// Tool input reduced to a JSON value for the wire, or `None` when absent/null.
pub(crate) fn input_value(value: Option<&Value>) -> Option<Value> {
    value.filter(|value| !value.is_null()).cloned()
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

/// Pending tool starts keyed by Harness id, so an end event without name/input still pairs.
pub(crate) type Pending<T> = HashMap<String, T>;
