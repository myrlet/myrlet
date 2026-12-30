//! Pi RPC (`pi --mode rpc`): JSONL commands with string `id`s, `response` records, session
//! events, and the extension UI sub-protocol.

use std::collections::{HashMap, VecDeque};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::harness::codec::{line, text, Decoded};
use crate::harness::state::{is_recent_steer_correlation, Command, Native, NativeReply, Op};

/// Dialog methods that block until answered; fire-and-forget methods expect nothing.
const DIALOGS: [&str; 4] = ["select", "confirm", "input", "editor"];
/// The ID of the one `get_state` query; no [`Op`] owns it, so its reply is protocol only.
const STATE_QUERY_ID: &str = "myrlet-state";

#[derive(Debug, Default)]
pub struct Codec {
    pending: HashMap<String, Op>,
    /// Outstanding steer request IDs mapped to their op for response correlation.
    pending_steers: HashMap<String, Op>,
    /// Accepted steering commands in native FIFO queue order, awaiting consumption.
    queued_steers: VecDeque<Op>,
    /// Last observed native steering-queue length.
    steering_len: usize,
    /// Queue decreases observed before their correlated response arrived.
    deferred_consumed: usize,
    /// Outstanding clear_queue command IDs.
    clear_queues: HashMap<String, Op>,
}

/// History-derived Pi protocol state persisted at a Round boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(in crate::harness) struct RecoveryState {
    steering_len: usize,
}

impl Codec {
    pub(in crate::harness) fn recovery_state(&self) -> RecoveryState {
        RecoveryState {
            steering_len: self.steering_len,
        }
    }

    pub(in crate::harness) fn from_recovery(state: RecoveryState) -> Self {
        Self {
            steering_len: state.steering_len,
            ..Self::default()
        }
    }

    /// The `get_state` query sent once before the first prompt: its reply names the native
    /// Session and model for the run record (`harness-integration.md`, run facts).
    pub fn get_state() -> Vec<u8> {
        line(&json!({"id": STATE_QUERY_ID, "type": "get_state"}))
    }

    pub fn encode(&mut self, op: Op, command: &Command) -> Vec<u8> {
        let id = format!("myrlet-{op}");
        let record = match command {
            Command::Prompt(message) => json!({"id": id, "type": "prompt", "message": message}),
            Command::Steer(message) => {
                self.pending_steers.insert(id.clone(), op);
                json!({"id": id, "type": "steer", "message": message})
            }
            Command::Interrupt => json!({"id": id, "type": "abort"}),
            Command::ClearQueue => {
                self.clear_queues.insert(id.clone(), op);
                json!({"id": id, "type": "clear_queue"})
            }
        };
        self.pending.insert(id, op);
        self.prune_steer_correlations(op);
        line(&record)
    }

    pub(in crate::harness) fn round_settled(&mut self) {
        for (id, _) in self.pending_steers.drain() {
            self.pending.remove(&id);
        }
        for (id, _) in self.clear_queues.drain() {
            self.pending.remove(&id);
        }
        self.queued_steers.clear();
        self.steering_len = 0;
        self.deferred_consumed = 0;
    }

    fn prune_steer_correlations(&mut self, newest: Op) {
        let stale: Vec<String> = self
            .pending_steers
            .iter()
            .filter(|(_, op)| !is_recent_steer_correlation(**op, newest))
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            self.pending_steers.remove(&id);
            self.pending.remove(&id);
        }
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match text(record, "type") {
            Some("response") => {
                let Some(id) = text(record, "id") else {
                    return decoded;
                };
                let clear = self.clear_queues.remove(id).is_some()
                    || text(record, "command") == Some("clear_queue");
                let steer = self.pending_steers.remove(id).is_some();
                let Some(op) = self.pending.remove(id) else {
                    return decoded;
                };
                let result = if record.get("success").and_then(Value::as_bool) == Some(true) {
                    Ok(reply_data(record.get("data")))
                } else {
                    Err(text(record, "error").unwrap_or("command failed").to_owned())
                };
                if steer && result.as_ref().is_ok_and(|reply| !reply.handled) {
                    self.queued_steers.push_back(op);
                    self.emit_consumed(&mut decoded);
                }
                if clear && result.is_ok() {
                    for steer_op in self.queued_steers.drain(..) {
                        decoded.events.push(Native::SteerCancelled { op: steer_op });
                    }
                    self.steering_len = 0;
                    self.deferred_consumed = 0;
                }
                decoded.events.push(Native::Response { op, result });
            }
            Some("agent_start") => decoded.events.push(Native::TurnStarted),
            Some("agent_settled") => decoded.events.push(Native::Settled {
                interrupted: record.get("aborted").and_then(Value::as_bool) == Some(true),
            }),
            Some("message_end") => {
                let Some(message) = record
                    .get("message")
                    .filter(|msg| text(msg, "role") == Some("assistant"))
                else {
                    return decoded;
                };
                if let Some(text) = pi_assistant_text(message) {
                    decoded.events.push(Native::Note {
                        text: Some(text),
                        usage: None,
                    });
                }
                if let Some(usage) = pi_usage(message) {
                    decoded.events.push(Native::Note {
                        text: None,
                        usage: Some(usage),
                    });
                }
            }
            Some("queue_update") => {
                let queue_len = |key: &str| {
                    record
                        .get(key)
                        .and_then(Value::as_array)
                        .map_or(0, Vec::len)
                };
                let steering_len = queue_len("steering");
                let count = steering_len + queue_len("followUp");
                let consumed = self.steering_len.saturating_sub(steering_len);
                self.steering_len = steering_len;
                if self.clear_queues.is_empty() && consumed > 0 {
                    self.deferred_consumed += consumed;
                    self.emit_consumed(&mut decoded);
                }
                decoded.events.push(Native::QueueChanged(
                    u32::try_from(count).unwrap_or(u32::MAX),
                ));
            }
            Some("extension_ui_request") => {
                let dialog = text(record, "method").is_some_and(|method| DIALOGS.contains(&method));
                if let (true, Some(id)) = (dialog, text(record, "id")) {
                    // Myrlet has no user to ask: dismiss the dialog, never invent an answer.
                    decoded.replies.push(line(
                        &json!({"type": "extension_ui_response", "id": id, "cancelled": true}),
                    ));
                }
            }
            _ => {}
        }
        decoded
    }

    // Queue decreases and steer acknowledgements can arrive in either order.
    fn emit_consumed(&mut self, decoded: &mut Decoded) {
        while self.deferred_consumed > 0 {
            let Some(op) = self.queued_steers.pop_front() else {
                break;
            };
            self.deferred_consumed -= 1;
            decoded.events.push(Native::SteerConsumed { op });
        }
    }
}

fn reply_data(data: Option<&Value>) -> NativeReply {
    let Some(data) = data else {
        return NativeReply::default();
    };
    NativeReply {
        handled: text(data, "disposition") == Some("handled"),
    }
}

fn pi_assistant_text(message: &Value) -> Option<String> {
    let blocks = message.get("content")?.as_array()?;
    let mut text = String::new();
    for block in blocks {
        if block.get("type").and_then(Value::as_str) == Some("text") {
            if let Some(part) = block.get("text").and_then(Value::as_str) {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(part);
            }
        }
    }
    (!text.trim().is_empty()).then_some(text)
}

fn pi_usage(message: &Value) -> Option<protocol::Usage> {
    let usage = message.get("usage")?;
    let tokens = |key: &str| usage.get(key).and_then(Value::as_u64);
    let turn = protocol::Usage {
        input_tokens: tokens("input"),
        output_tokens: tokens("output"),
        cache_read_tokens: tokens("cacheRead"),
        cache_write_tokens: tokens("cacheWrite"),
        ..Default::default()
    };
    (turn != protocol::Usage::default()).then_some(turn)
}

#[cfg(test)]
mod tests {

    use super::*;

    fn decode(codec: &mut Codec, raw: &str) -> Decoded {
        codec.decode(&serde_json::from_str(raw).unwrap())
    }

    #[test]
    fn commands_are_framed_as_documented() {
        let mut codec = Codec::default();
        let bytes = codec.encode(3, &Command::Prompt("hi\nthere".into()));
        assert_eq!(bytes.last(), Some(&b'\n'));
        assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 1);
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            value,
            json!({"id":"myrlet-3","type":"prompt","message":"hi\nthere"})
        );
        let steer: Value =
            serde_json::from_slice(&codec.encode(5, &Command::Steer("x".into()))).unwrap();
        assert_eq!(steer["type"], "steer");
        let abort: Value = serde_json::from_slice(&codec.encode(6, &Command::Interrupt)).unwrap();
        assert_eq!(abort, json!({"id":"myrlet-6","type":"abort"}));
        let clear: Value = serde_json::from_slice(&codec.encode(7, &Command::ClearQueue)).unwrap();
        assert_eq!(clear, json!({"id":"myrlet-7","type":"clear_queue"}));
    }

    #[test]
    fn expired_steer_correlations_are_bounded_and_cleared_on_settlement() {
        let window = crate::harness::state::STEER_CORRELATION_WINDOW;
        let mut codec = Codec::default();
        for op in 1..=window + 1 {
            codec.encode(op, &Command::Steer("late".into()));
        }
        assert_eq!(codec.pending_steers.len(), window as usize);
        assert_eq!(codec.pending.len(), window as usize);
        assert!(!codec.pending_steers.contains_key("myrlet-1"));
        assert!(!codec.pending.contains_key("myrlet-1"));

        codec.round_settled();
        assert!(codec.pending_steers.is_empty());
        assert!(codec.pending.is_empty());
    }

    #[test]
    fn round_settlement_discards_queued_steer_correlation_before_the_next_round() {
        for drop_before_ack in [false, true] {
            let mut codec = Codec::default();
            codec.encode(1, &Command::Steer("old".into()));
            if drop_before_ack {
                assert_eq!(
                    decode(
                        &mut codec,
                        r#"{"type":"queue_update","steering":["old"],"followUp":[]}"#
                    )
                    .events,
                    vec![Native::QueueChanged(1)]
                );
                assert_eq!(
                    decode(
                        &mut codec,
                        r#"{"type":"queue_update","steering":[],"followUp":[]}"#
                    )
                    .events,
                    vec![Native::QueueChanged(0)],
                    "without the ACK the old drop is deferred"
                );
            } else {
                assert_eq!(
                    decode(
                        &mut codec,
                        r#"{"id":"myrlet-1","type":"response","command":"steer","success":true,"data":{"disposition":"queued"}}"#
                    )
                    .events,
                    vec![Native::Response {
                        op: 1,
                        result: Ok(NativeReply::default())
                    }]
                );
                assert_eq!(
                    decode(
                        &mut codec,
                        r#"{"type":"queue_update","steering":["old"],"followUp":[]}"#
                    )
                    .events,
                    vec![Native::QueueChanged(1)]
                );
            }

            codec.round_settled();

            codec.encode(2, &Command::Steer("new".into()));
            assert_eq!(
                decode(
                    &mut codec,
                    r#"{"type":"queue_update","steering":["new"],"followUp":[]}"#
                )
                .events,
                vec![Native::QueueChanged(1)]
            );
            assert_eq!(
                decode(
                    &mut codec,
                    r#"{"id":"myrlet-2","type":"response","command":"steer","success":true,"data":{"disposition":"queued"}}"#
                )
                .events,
                vec![Native::Response {
                    op: 2,
                    result: Ok(NativeReply::default())
                }],
                "drop_before_ack={drop_before_ack}"
            );
            assert_eq!(
                decode(
                    &mut codec,
                    r#"{"type":"queue_update","steering":[],"followUp":[]}"#
                )
                .events,
                vec![Native::SteerConsumed { op: 2 }, Native::QueueChanged(0)],
                "drop_before_ack={drop_before_ack}"
            );
        }
    }

    #[test]
    fn round_settlement_discards_a_late_clear_queue_correlation() {
        let mut codec = Codec::default();
        codec.encode(1, &Command::ClearQueue);
        codec.round_settled();

        codec.encode(2, &Command::Steer("new".into()));
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"queue_update","steering":["new"],"followUp":[]}"#
            )
            .events,
            vec![Native::QueueChanged(1)]
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"queue_update","steering":[],"followUp":[]}"#
            )
            .events,
            vec![Native::QueueChanged(0)],
            "a settled clear_queue must not suppress the new round's consumption"
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"id":"myrlet-2","type":"response","command":"steer","success":true,"data":{"disposition":"queued"}}"#
            )
            .events,
            vec![
                Native::SteerConsumed { op: 2 },
                Native::Response {
                    op: 2,
                    result: Ok(NativeReply::default())
                }
            ]
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"id":"myrlet-1","type":"response","command":"clear_queue","success":true,"data":{"steering":[],"followUp":[]}}"#
            ),
            Decoded::default()
        );
    }

    #[test]
    fn responses_settlement_and_queue_are_decoded() {
        let mut codec = Codec::default();
        codec.encode(8, &Command::Prompt("p".into()));
        let rejected = decode(
            &mut codec,
            r#"{"id":"myrlet-8","type":"response","command":"prompt","success":false,"error":"busy"}"#,
        );
        assert_eq!(
            rejected.events,
            vec![Native::Response {
                op: 8,
                result: Err("busy".into())
            }]
        );
        // clear_queue is correlated by the id Myrlet sends, exactly like the other commands.
        codec.encode(9, &Command::ClearQueue);
        let cleared = decode(
            &mut codec,
            r#"{"id":"myrlet-9","type":"response","command":"clear_queue","success":true,"data":{}}"#,
        );
        assert_eq!(
            cleared.events,
            vec![Native::Response {
                op: 9,
                result: Ok(NativeReply::default())
            }]
        );
        assert_eq!(
            decode(&mut codec, r#"{"type":"turn_end"}"#),
            Decoded::default()
        );
        assert_eq!(
            decode(&mut codec, r#"{"type":"agent_end"}"#),
            Decoded::default()
        );
        assert_eq!(
            decode(&mut codec, r#"{"type":"agent_settled","aborted":true}"#).events,
            vec![Native::Settled { interrupted: true }]
        );
        assert_eq!(
            decode(&mut codec, r#"{"type":"agent_settled","aborted":false}"#).events,
            vec![Native::Settled { interrupted: false }]
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"queue_update","steering":["s"],"followUp":["f","g"]}"#
            )
            .events,
            vec![Native::QueueChanged(3)]
        );
    }

    /// `message_end` carries the assistant text and its per-message Usage delta; the codec
    /// hands both to the Round Result path, while Activity ignores them.
    #[test]
    fn message_end_reports_assistant_text_and_usage() {
        let mut codec = Codec::default();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"DONE"}],"usage":{"input":42,"output":3,"cacheRead":1536,"cacheWrite":0}}}"#
            )
            .events,
            vec![
                Native::Note {
                    text: Some("DONE".into()),
                    usage: None,
                },
                Native::Note {
                    text: None,
                    usage: Some(protocol::Usage {
                        input_tokens: Some(42),
                        output_tokens: Some(3),
                        cache_read_tokens: Some(1536),
                        cache_write_tokens: Some(0),
                        reasoning_tokens: None,
                    }),
                }
            ]
        );
    }

    #[test]
    fn usage_only_requires_an_assistant_and_one_valid_counter() {
        let mut codec = Codec::default();
        let record = |role: &str| {
            json!({"type":"message_end","message":{
                "role":role,"usage":{"input":-1,"output":0,"cacheRead":"3"}
            }})
        };
        assert!(codec.decode(&record("user")).events.is_empty());
        assert_eq!(
            codec.decode(&record("assistant")).events,
            vec![Native::Note {
                text: None,
                usage: Some(protocol::Usage {
                    output_tokens: Some(0),
                    ..Default::default()
                }),
            }]
        );
    }

    #[test]
    fn queue_drop_before_steer_ack_emits_consumption_before_response() {
        let mut codec = Codec::default();
        codec.encode(7, &Command::Steer("next".into()));
        codec.decode(&json!({"type":"queue_update","steering":["next"]}));
        let drop = codec.decode(&json!({"type":"queue_update","steering":[],"followUp":["later"]}));
        assert_eq!(drop.events, vec![Native::QueueChanged(1)]);
        let ack = codec.decode(&json!({"type":"response","id":"myrlet-7","success":true}));
        assert_eq!(
            ack.events,
            vec![
                Native::SteerConsumed { op: 7 },
                Native::Response {
                    op: 7,
                    result: Ok(NativeReply::default())
                },
            ]
        );
    }

    #[test]
    fn the_state_query_is_framed_and_its_reply_is_protocol_only() {
        let query: Value = serde_json::from_slice(&Codec::get_state()).unwrap();
        assert_eq!(query, json!({"id":"myrlet-state","type":"get_state"}));
        let mut codec = Codec::default();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"id":"myrlet-state","type":"response","command":"get_state","success":true,"data":{"sessionId":"s1"}}"#
            ),
            Decoded::default()
        );
    }

    #[test]
    fn steer_consumption_follows_queue_order_and_clear_queue_cancels() {
        let mut codec = Codec::default();
        // An initial prompt with the same text as a Steer must not be mistaken for consumption.
        let _ = codec.encode(1, &Command::Prompt("same".into()));
        let steer: Value =
            serde_json::from_slice(&codec.encode(11, &Command::Steer("same".into()))).unwrap();
        assert_eq!(steer["type"], "steer");
        let queued = decode(
            &mut codec,
            r#"{"id":"myrlet-11","type":"response","command":"steer","success":true,"data":{"disposition":"queued"}}"#,
        );
        assert_eq!(
            queued.events,
            vec![Native::Response {
                op: 11,
                result: Ok(NativeReply::default())
            }]
        );
        // Pi expands /skill commands before queuing; correlation must not depend on text.
        let expanded = decode(
            &mut codec,
            r#"{"type":"queue_update","steering":["expanded skill body"],"followUp":[]}"#,
        );
        assert_eq!(expanded.events, vec![Native::QueueChanged(1)]);
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"message_start","message":{"role":"user","content":[{"type":"text","text":"expanded skill body"}]}}"#
            ),
            Decoded::default()
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"message_start","message":{"role":"user","content":[{"type":"text","text":"same"}]}}"#
            ),
            Decoded::default(),
            "an identical initial-prompt message_start cannot consume the Steer"
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"queue_update","steering":[],"followUp":[]}"#
            )
            .events,
            vec![Native::SteerConsumed { op: 11 }, Native::QueueChanged(0)]
        );

        // clear_queue emits cancellations, not consumption, even when its queue_update arrives
        // before the correlated clear_queue response.
        let _ = codec.encode(12, &Command::Steer("/skill:withdraw".into()));
        let queued = decode(
            &mut codec,
            r#"{"id":"myrlet-12","type":"response","command":"steer","success":true,"data":{"disposition":"queued"}}"#,
        );
        assert_eq!(
            queued.events,
            vec![Native::Response {
                op: 12,
                result: Ok(NativeReply::default())
            }]
        );
        let _ = codec.encode(13, &Command::ClearQueue);
        let during = decode(
            &mut codec,
            r#"{"type":"queue_update","steering":[],"followUp":[]}"#,
        );
        assert_eq!(during.events, vec![Native::QueueChanged(0)]);
        let cleared = decode(
            &mut codec,
            r#"{"id":"myrlet-13","type":"response","command":"clear_queue","success":true,"data":{"steering":["withdraw"],"followUp":[]}}"#,
        );
        assert_eq!(
            cleared.events,
            vec![
                Native::SteerCancelled { op: 12 },
                Native::Response {
                    op: 13,
                    result: Ok(NativeReply::default())
                }
            ]
        );
    }

    #[test]
    fn dialogs_are_cancelled_and_notifications_ignored() {
        let mut codec = Codec::default();
        let decoded = decode(
            &mut codec,
            r#"{"type":"extension_ui_request","id":"u1","method":"confirm","title":"ok?"}"#,
        );
        let reply: Value = serde_json::from_slice(&decoded.replies[0]).unwrap();
        assert_eq!(
            reply,
            json!({"type":"extension_ui_response","id":"u1","cancelled":true})
        );
        let notify = decode(
            &mut codec,
            r#"{"type":"extension_ui_request","id":"u2","method":"notify","message":"x"}"#,
        );
        assert!(notify.replies.is_empty());
    }
}
