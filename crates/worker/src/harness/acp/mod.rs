//! Agent Client Protocol (ACP) generic Harness: stdio newline-delimited JSON-RPC 2.0.

pub(crate) mod activity;
pub(crate) mod codec;

use serde_json::{Map, Value};

use super::{Handshake, Harness, Launch, ModelArg};

fn supports_load(result: &Value) -> bool {
    result
        .pointer("/agentCapabilities/loadSession")
        .and_then(Value::as_bool)
        == Some(true)
}

fn session_update<'a>(
    params: Option<&'a Value>,
    session: Option<&str>,
) -> Option<(&'a str, &'a Map<String, Value>)> {
    let params = params?;
    if params.get("sessionId")?.as_str()? != session? {
        return None;
    }
    let update = params.get("update")?.as_object()?;
    let kind = update
        .get("sessionUpdate")
        .and_then(Value::as_str)
        .unwrap_or_default();
    Some((kind, update))
}

pub(super) fn harness() -> Harness {
    Harness {
        launch: &LAUNCH,
        profile: super::state::Profile {
            acks_prompt: true,
            prompt_ack_on_write: true,
            // ACP has no Steer operation; a running Append is explicitly unsupported.
            native_steer: false,
            capability_gated: false,
            steer_fallback_next_turn: false,
            withdraw_queued_before_interrupt: false,
            turn_id_required: false,
            // `session/cancel` is a notification; the cancelled prompt record settles it.
            native_interrupt: true,
            interrupt_receipt_required: false,
        },
        codec: || super::codec::Codec::Acp(codec::Codec::default()),
    }
}

static LAUNCH: Launch = Launch {
    args: &[],
    // The operator supplies the agent's invocation through `args` in `worker.yaml`.
    model: ModelArg::SessionOpen,
    handshake: Handshake::Acp,
};

/// Bounded accumulated stream text. Storage never exceeds `limit` bytes; the preview adds
/// one explicit truncation marker while still fitting inside `limit`.
#[derive(Debug)]
pub(super) struct TextAccum {
    text: String,
    total: usize,
    limit: usize,
}

impl TextAccum {
    pub(super) fn new(limit: usize) -> Self {
        Self {
            text: String::new(),
            total: 0,
            limit,
        }
    }

    pub(super) fn restore(text: String, total: usize, limit: usize) -> Self {
        let mut stored = text;
        if stored.len() > limit {
            let mut end = limit;
            while end > 0 && !stored.is_char_boundary(end) {
                end -= 1;
            }
            stored.truncate(end);
        }
        Self {
            text: stored,
            total,
            limit,
        }
    }

    pub(super) fn clear(&mut self) {
        self.text.clear();
        self.total = 0;
    }

    pub(super) fn push(&mut self, chunk: &str) {
        self.total = self.total.saturating_add(chunk.len());
        if self.text.len() >= self.limit {
            return;
        }
        let remaining = self.limit - self.text.len();
        let mut end = chunk.len().min(remaining);
        while end > 0 && !chunk.is_char_boundary(end) {
            end -= 1;
        }
        self.text.push_str(&chunk[..end]);
    }

    pub(super) fn total(&self) -> usize {
        self.total
    }

    pub(super) fn stored(&self) -> &str {
        &self.text
    }

    pub(super) fn preview(&self) -> Option<String> {
        if self.total == 0 {
            return None;
        }
        if self.total <= self.limit {
            return Some(self.text.clone());
        }
        let mut head = self.text.len().min(self.limit);
        loop {
            let omitted = self.total.saturating_sub(head);
            let marker = format!("…[truncated {omitted} bytes]");
            if head + marker.len() <= self.limit {
                break;
            }
            let next = self.limit.saturating_sub(marker.len());
            if next >= head {
                break;
            }
            head = next;
        }
        while head > 0 && !self.text.is_char_boundary(head) {
            head -= 1;
        }
        let omitted = self.total.saturating_sub(head);
        Some(format!(
            "{}…[truncated {omitted} bytes]",
            &self.text[..head]
        ))
    }
}
