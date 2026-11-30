//! Normalized Harness activity: turn one Harness's stdout JSONL into Messages, paired Tool
//! Calls, a Summary, and run facts. Pure functions over lines, no I/O and no runtime wiring.

use std::collections::HashMap;

use serde_json::{Map, Value};

use crate::HarnessKind;

mod claude;
mod codex;
mod pi;
pub mod tail;

/// One normalized item from a Harness stream, in emission order.
#[derive(Debug, Clone, PartialEq)]
pub enum Activity {
    /// Assistant text.
    Message { text: String },
    /// A tool call, emitted as [`ToolStatus::Running`] at start and again as
    /// [`ToolStatus::Completed`] when its result arrives.
    ToolCall(ToolCall),
    /// The Harness's own final summary, when it declares one.
    Summary { text: String },
}

/// One tool call; `key` is the Harness-local id used to pair start and end.
#[derive(Debug, Clone, PartialEq)]
pub struct ToolCall {
    pub key: String,
    pub name: String,
    /// File-modifying tools keep only `{ "paths": [...], "kind": ... }`, never content.
    pub input: Value,
    pub output: Option<String>,
    pub is_error: Option<bool>,
    pub status: ToolStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Running,
    Completed,
}

/// Normalized token usage: non-cached input, output, cache read/write, and reasoning.
/// Any value the Harness does not emit stays `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Usage {
    pub input_tokens: Option<u64>,
    pub output_tokens: Option<u64>,
    pub cache_read_tokens: Option<u64>,
    pub cache_write_tokens: Option<u64>,
    pub reasoning_tokens: Option<u64>,
}

/// Run facts read from the Harness output; observational only.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunFacts {
    pub model: Option<String>,
    pub session_id: Option<String>,
    pub usage: Usage,
}

/// Incremental parser for one Harness stream. Feed it one line at a time; it returns the
/// activities that line produced and accumulates run facts as they become known.
pub struct ActivityParser {
    facts: RunFacts,
    inner: Inner,
}

enum Inner {
    Claude(claude::ClaudeParser),
    Codex(codex::CodexParser),
    Pi(pi::PiParser),
}

impl ActivityParser {
    pub fn new(kind: HarnessKind) -> Self {
        Self::with_facts(kind, RunFacts::default())
    }

    /// A parser resuming from persisted run facts.
    pub fn with_facts(kind: HarnessKind, facts: RunFacts) -> Self {
        let inner = match kind {
            HarnessKind::Claude => Inner::Claude(claude::ClaudeParser::default()),
            HarnessKind::Codex => Inner::Codex(codex::CodexParser::default()),
            HarnessKind::Pi => Inner::Pi(pi::PiParser::default()),
        };
        Self { facts, inner }
    }

    /// Parse one line. Unparsable or non-object lines produce nothing and never panic.
    pub fn push_line(&mut self, line: &str) -> Vec<Activity> {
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

    /// Flush items only known once the stream has ended: the Summary for Harnesses whose
    /// summary is their last assistant text (Codex, Pi). Call after the last line.
    pub fn finish(&mut self) -> Vec<Activity> {
        let mut out = Vec::new();
        match &mut self.inner {
            Inner::Claude(parser) => parser.finish(&mut out),
            Inner::Codex(parser) => parser.finish(&mut out),
            Inner::Pi(parser) => parser.finish(&mut out),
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
fn string_field<'a>(obj: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    obj.get(key).and_then(Value::as_str)
}

/// String field of a JSON value; non-objects yield `None`.
fn value_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

/// Unsigned integer field of a JSON object.
fn u64_field(obj: &Map<String, Value>, key: &str) -> Option<u64> {
    obj.get(key).and_then(Value::as_u64)
}

/// Flatten a tool result that is either a string or an array of `{ "type": "text", "text" }`.
fn text_content(value: &Value) -> Option<String> {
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

/// File-edit input: only the file paths and the change kind, never content or diffs.
fn file_input(paths: Vec<String>, kind: &str) -> Value {
    let mut obj = Map::new();
    obj.insert(
        "paths".to_owned(),
        Value::Array(paths.into_iter().map(Value::String).collect()),
    );
    obj.insert("kind".to_owned(), Value::String(kind.to_owned()));
    Value::Object(obj)
}

pub(crate) fn message(text: impl Into<String>) -> Activity {
    Activity::Message { text: text.into() }
}

pub(crate) fn summary(text: impl Into<String>) -> Activity {
    Activity::Summary { text: text.into() }
}

pub(crate) fn running(key: String, name: String, input: Value) -> Activity {
    Activity::ToolCall(ToolCall {
        key,
        name,
        input,
        output: None,
        is_error: None,
        status: ToolStatus::Running,
    })
}

pub(crate) fn completed(
    key: String,
    name: String,
    input: Value,
    output: Option<String>,
    is_error: Option<bool>,
) -> Activity {
    Activity::ToolCall(ToolCall {
        key,
        name,
        input,
        output,
        is_error,
        status: ToolStatus::Completed,
    })
}

/// Pending tool starts keyed by Harness id, so an end event without name/input still pairs.
type Pending = HashMap<String, (String, Value)>;
