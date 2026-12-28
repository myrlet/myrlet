//! Completion of streamed Pi blocks when the final message snapshot omits them.

use protocol as p;

use super::super::{BlockState, PiParser};
use super::text::{emit_text_block, has_display_text};
use crate::activity::{reasoning_event, ActivityEvent, ActivityStatus};

impl PiParser {
    /// A final message snapshot without a block for an already streamed text or thinking
    /// block still ends that block; keep its observed display text and close it instead of
    /// leaving it running.
    pub(super) fn complete_open_blocks(&mut self, out: &mut Vec<ActivityEvent>) {
        let Some((msg_key, role, suppressed, tool_result, timestamp_ms)) =
            self.message.as_ref().map(|message| {
                (
                    message.key.clone(),
                    message.role,
                    message.suppressed,
                    message.tool_result,
                    message.timestamp_ms,
                )
            })
        else {
            return;
        };
        if suppressed || tool_result {
            return;
        }
        enum Completion {
            Text {
                index: usize,
                text: String,
            },
            Thinking {
                index: usize,
                display: String,
                duration_ms: Option<u64>,
            },
        }
        let mut completions = Vec::new();
        {
            let Some(message) = self.message.as_mut() else {
                return;
            };
            for (index, block) in message.blocks.iter_mut().enumerate() {
                match block {
                    BlockState::Text { text, completed } => {
                        if !*completed && has_display_text(text) {
                            *completed = true;
                            completions.push(Completion::Text {
                                index,
                                text: text.clone(),
                            });
                        }
                    }
                    BlockState::Thinking {
                        display,
                        duration_ms,
                        completed,
                    } => {
                        if !*completed {
                            *completed = true;
                            if let Some(display) =
                                display.as_ref().filter(|text| !text.trim().is_empty())
                            {
                                completions.push(Completion::Thinking {
                                    index,
                                    display: display.clone(),
                                    duration_ms: *duration_ms,
                                });
                            }
                        }
                    }
                    BlockState::ToolCall | BlockState::Other => {}
                }
            }
        }
        for completion in completions {
            match completion {
                Completion::Text { index, text } => {
                    let key = format!("pi-msg:{msg_key}:{index}");
                    emit_text_block(
                        key,
                        role,
                        text,
                        ActivityStatus::Completed,
                        timestamp_ms,
                        out,
                    );
                }
                Completion::Thinking {
                    index,
                    display,
                    duration_ms,
                } => {
                    let key = format!("pi-think:{msg_key}:{index}");
                    let mut event = reasoning_event(
                        Some(key),
                        p::ReasoningData {
                            status: ActivityStatus::Completed,
                            text: None,
                            display_summary: Some(display),
                            duration_ms,
                            estimated_tokens: None,
                        },
                    );
                    event.timestamp_ms = timestamp_ms;
                    out.push(event);
                }
            }
        }
    }
}
