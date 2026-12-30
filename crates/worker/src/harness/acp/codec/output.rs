//! Bounded per-turn message selection, usage and prompt completion evidence.

use serde_json::Value;

use super::Codec;
use crate::activity::u64_field;
use crate::harness::acp::TextAccum;
use crate::harness::codec::{round_note, text, Decoded};
use crate::harness::state::{Native, NativeReply, Op};

#[derive(Debug)]
pub(super) struct TurnText {
    /// Monotonic order of the last observed assistant text chunk in the active turn.
    next_text_order: u64,
    /// Current attributed assistant message for the active turn's Round Result.
    attributed_message: Option<AttributedMessage>,
    /// Unattributed assistant chunks (for example a leading warning without `messageId`).
    unattributed_message: TextAccum,
    /// Order of the last chunk appended to `unattributed_message`.
    unattributed_order: u64,
    /// Last complete attributed assistant message observed in the active turn.
    last_attributed: Option<OrderedText>,
    /// Last complete unattributed assistant block observed in the active turn.
    last_unattributed: Option<OrderedText>,
}

#[derive(Debug)]
struct AttributedMessage {
    id: String,
    text: TextAccum,
    last_order: u64,
}

#[derive(Debug, Clone)]
struct OrderedText {
    order: u64,
    text: String,
}

impl Default for TurnText {
    fn default() -> Self {
        Self {
            next_text_order: 0,
            attributed_message: None,
            unattributed_message: TextAccum::new(protocol::MAX_OUTPUT_TEXT_BYTES),
            unattributed_order: 0,
            last_attributed: None,
            last_unattributed: None,
        }
    }
}

impl TurnText {
    pub(super) fn append_message(&mut self, chunk: &str, message_id: Option<&str>) {
        self.next_text_order = self.next_text_order.saturating_add(1);
        let order = self.next_text_order;
        let Some(id) = message_id else {
            self.unattributed_order = order;
            self.unattributed_message.push(chunk);
            return;
        };
        let starts_new = self
            .attributed_message
            .as_ref()
            .is_none_or(|message| message.id != id);
        // Even a resumed message ID separates consecutive unattributed blocks.
        self.finish_unattributed();
        if starts_new {
            self.finish_attributed();
            self.attributed_message = Some(AttributedMessage {
                id: id.to_owned(),
                text: TextAccum::new(protocol::MAX_OUTPUT_TEXT_BYTES),
                last_order: order,
            });
        }
        if let Some(message) = &mut self.attributed_message {
            message.text.push(chunk);
            message.last_order = order;
        }
    }

    fn finish_attributed(&mut self) {
        if let Some(message) = self.attributed_message.take() {
            if let Some(text) = message.text.preview() {
                self.last_attributed = Some(OrderedText {
                    order: message.last_order,
                    text,
                });
            }
        }
    }

    fn finish_unattributed(&mut self) {
        if let Some(text) = self.unattributed_message.preview() {
            self.last_unattributed = Some(OrderedText {
                order: self.unattributed_order,
                text,
            });
        }
        self.unattributed_message.clear();
        self.unattributed_order = 0;
    }

    pub(super) fn close_message_boundary(&mut self) {
        self.finish_attributed();
        self.finish_unattributed();
    }

    pub(super) fn final_message_text(&self) -> Option<String> {
        let open_attributed = self.attributed_message.as_ref().and_then(|message| {
            message
                .text
                .preview()
                .map(|text| (message.last_order, text))
        });
        let open_unattributed = self
            .unattributed_message
            .preview()
            .map(|text| (self.unattributed_order, text));
        let completed = [
            self.last_attributed
                .as_ref()
                .map(|last| (last.order, last.text.clone())),
            self.last_unattributed
                .as_ref()
                .map(|last| (last.order, last.text.clone())),
        ];
        open_attributed
            .into_iter()
            .chain(open_unattributed)
            .chain(completed.into_iter().flatten())
            .max_by_key(|(order, _)| *order)
            .map(|(_, text)| text)
    }
}

impl Codec {
    pub(super) fn prompt_finished(
        &mut self,
        op: Op,
        result: Result<&Value, &str>,
        decoded: &mut Decoded,
    ) {
        self.prompt_in_flight = false;
        self.needs_load = self.can_load;
        let round_text = std::mem::take(&mut self.text).final_message_text();
        match result {
            Ok(value) => {
                let round_usage = acp_usage(value);
                match text(value, "stopReason").filter(|stop| !stop.trim().is_empty()) {
                    Some(stop) => {
                        let interrupted = stop == "cancelled";
                        decoded.events.push(Native::Response {
                            op,
                            result: Ok(NativeReply::default()),
                        });
                        push_round_note(round_text, round_usage, decoded);
                        decoded.events.push(Native::Settled { interrupted });
                    }
                    None => {
                        tracing::warn!("ACP session/prompt response is missing stopReason");
                        decoded.events.push(Native::Response {
                            op,
                            result: Err("ACP session/prompt response is missing stopReason".into()),
                        });
                        if self.turn_activity {
                            push_round_note(round_text, round_usage, decoded);
                            decoded.events.push(Native::Settled { interrupted: false });
                        }
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "ACP session/prompt failed");
                decoded.events.push(Native::Response {
                    op,
                    result: Err(error.to_owned()),
                });
                if self.turn_activity {
                    push_round_note(round_text, None, decoded);
                    decoded.events.push(Native::Settled { interrupted: false });
                }
            }
        }
    }
}

fn push_round_note(text: Option<String>, usage: Option<protocol::Usage>, decoded: &mut Decoded) {
    if let Some(note) = round_note(text, usage) {
        decoded.events.push(note);
    }
}

/// Map ACP `session/prompt` `result.usage` into normalized usage. Absent counters stay
/// `None`; an explicitly reported zero stays `Some(0)`. Context-window `usage_update`
/// (`used`/`size`) is never read here.
fn acp_usage(result: &Value) -> Option<protocol::Usage> {
    let usage = result.get("usage")?.as_object()?;
    let turn = protocol::Usage {
        input_tokens: u64_field(usage, "inputTokens"),
        output_tokens: u64_field(usage, "outputTokens"),
        cache_read_tokens: u64_field(usage, "cachedReadTokens"),
        cache_write_tokens: u64_field(usage, "cachedWriteTokens"),
        reasoning_tokens: u64_field(usage, "thoughtTokens"),
    };
    (turn != protocol::Usage::default()).then_some(turn)
}
