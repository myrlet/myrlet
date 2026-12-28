//! Bounded streaming rows and their checkpoint representation.

use protocol as p;
use serde_json::Value;

use super::AcpParser;
use crate::activity::{message_event, reasoning_event, ActivityEvent, ActivityStatus};
use crate::harness::acp::TextAccum;

/// Bounded message and reasoning accumulation; raw stdout stays in the Task archive.
const STREAM_TEXT_LIMIT: usize = 64 * 1024;
/// Emit a streaming update at least this far apart so a long chunk stream stays linear.
const STREAM_MIN_STEP: usize = 1024;

pub(super) struct StreamAccum {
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

    fn from_snapshot(snapshot: StreamSnapshot) -> Self {
        Self {
            key: snapshot.key,
            text: TextAccum::restore(snapshot.text, snapshot.total, STREAM_TEXT_LIMIT),
            emitted_total: snapshot.emitted_total,
            next_emit: snapshot.next_emit,
        }
    }
}

impl AcpParser {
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

    pub(super) fn append_message(&mut self, chunk: &str, kind: &str, out: &mut Vec<ActivityEvent>) {
        let state = self.current_message.get_or_insert_with(|| {
            self.message_seq += 1;
            StreamAccum::new(format!("acp-msg-{}", self.message_seq))
        });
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

    pub(super) fn append_thought(&mut self, chunk: &str, kind: &str, out: &mut Vec<ActivityEvent>) {
        let state = self.current_thought.get_or_insert_with(|| {
            self.thought_seq += 1;
            StreamAccum::new(format!("acp-thought-{}", self.thought_seq))
        });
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

    pub(super) fn close_message(&mut self, out: &mut Vec<ActivityEvent>) {
        if self
            .current_message
            .as_ref()
            .is_some_and(StreamAccum::needs_flush)
        {
            self.emit_message("agent_message_chunk", out);
        }
        self.current_message = None;
    }

    pub(super) fn close_thought(&mut self, out: &mut Vec<ActivityEvent>) {
        if self
            .current_thought
            .as_ref()
            .is_some_and(StreamAccum::needs_flush)
        {
            self.emit_thought("agent_thought_chunk", out);
        }
        self.current_thought = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restored_stream_keeps_the_key_and_flushes_a_bounded_utf8_tail_once() {
        let mut parser = AcpParser::new();
        let mut out = Vec::new();
        let chunk = "界".repeat(STREAM_TEXT_LIMIT / 3);
        parser.append_message(&chunk, "agent_message_chunk", &mut out);
        let key = out[0].key.clone();
        let mut restored = AcpParser::new();
        restored.restore(&parser.snapshot());
        restored.append_message("界", "agent_message_chunk", &mut out);
        restored.append_message("more", "agent_message_chunk", &mut out);
        let before = out.len();
        restored.close_message(&mut out);
        restored.close_message(&mut out);
        assert_eq!(out.len(), before + 1);
        let last = out.last().unwrap();
        assert!(key.is_some());
        assert_eq!(last.key, key);
        let p::ActivityData::Message(message) = &last.data else {
            panic!("not a message")
        };
        assert!(message.text.len() <= STREAM_TEXT_LIMIT);
        assert!(message.text.contains("…[truncated "));
        assert!(restored.snapshot()["message"].is_null());
    }
}
