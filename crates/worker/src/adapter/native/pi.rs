//! Pi RPC (`pi --mode rpc`): JSONL commands with string `id`s, `response` records, session
//! events, and the extension UI sub-protocol.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::codec::{line, text, Decoded};
use super::state::{Command, Native, NativeReply, Op};

/// Dialog methods that block until answered; fire-and-forget methods expect nothing.
const DIALOGS: [&str; 4] = ["select", "confirm", "input", "editor"];
/// The ID of the one `get_state` query; no [`Op`] owns it, so its reply is protocol only.
const STATE_QUERY_ID: &str = "myrlet-state";

#[derive(Debug, Default)]
pub struct PiCodec {
    pending: HashMap<String, Op>,
}

impl PiCodec {
    /// The `get_state` query sent once before the first prompt: its reply names the native
    /// Session and model for the run record (`harness-integration.md`, run facts).
    pub fn get_state() -> Vec<u8> {
        line(&json!({"id": STATE_QUERY_ID, "type": "get_state"}))
    }

    pub fn encode(&mut self, op: Op, command: &Command) -> Vec<u8> {
        let id = format!("myrlet-{op}");
        let record = match command {
            Command::Prompt(message) => json!({"id": id, "type": "prompt", "message": message}),
            Command::Steer(message) => json!({"id": id, "type": "steer", "message": message}),
            Command::FollowUp(message) => {
                json!({"id": id, "type": "follow_up", "message": message})
            }
            Command::Interrupt => json!({"id": id, "type": "abort"}),
            Command::ClearQueue => json!({"id": id, "type": "clear_queue"}),
        };
        self.pending.insert(id, op);
        line(&record)
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match text(record, "type") {
            Some("response") => {
                let Some(op) = text(record, "id").and_then(|id| self.pending.remove(id)) else {
                    return decoded;
                };
                let result = if record.get("success").and_then(Value::as_bool) == Some(true) {
                    Ok(reply_data(record.get("data")))
                } else {
                    Err(text(record, "error").unwrap_or("command failed").to_owned())
                };
                decoded.events.push(Native::Response { op, result });
            }
            Some("agent_start") => decoded.events.push(Native::TurnStarted),
            Some("agent_settled") => decoded.events.push(Native::Settled),
            Some("queue_update") => {
                let count = queue_texts(record).len();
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
}

fn reply_data(data: Option<&Value>) -> NativeReply {
    let Some(data) = data else {
        return NativeReply::default();
    };
    NativeReply {
        handled: text(data, "disposition") == Some("handled"),
        cleared: queue_texts(data),
    }
}

/// Steering then follow-up texts of a `queue_update` or `clear_queue` payload.
fn queue_texts(value: &Value) -> Vec<String> {
    ["steering", "followUp"]
        .iter()
        .filter_map(|key| value.get(*key).and_then(Value::as_array))
        .flatten()
        .filter_map(|item| item.as_str().map(str::to_owned))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(codec: &mut PiCodec, raw: &str) -> Decoded {
        codec.decode(&serde_json::from_str(raw).unwrap())
    }

    #[test]
    fn commands_are_framed_as_documented() {
        let mut codec = PiCodec::default();
        let bytes = codec.encode(3, &Command::Prompt("hi\nthere".into()));
        assert_eq!(bytes.last(), Some(&b'\n'));
        assert_eq!(bytes.iter().filter(|byte| **byte == b'\n').count(), 1);
        let value: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(
            value,
            json!({"id":"myrlet-3","type":"prompt","message":"hi\nthere"})
        );
        let abort: Value = serde_json::from_slice(&codec.encode(4, &Command::Interrupt)).unwrap();
        assert_eq!(abort, json!({"id":"myrlet-4","type":"abort"}));
        let follow: Value =
            serde_json::from_slice(&codec.encode(5, &Command::FollowUp("x".into()))).unwrap();
        assert_eq!(follow["type"], "follow_up");
    }

    #[test]
    fn responses_settlement_and_queue_are_decoded() {
        let mut codec = PiCodec::default();
        codec.encode(7, &Command::ClearQueue);
        let decoded = decode(
            &mut codec,
            r#"{"id":"myrlet-7","type":"response","command":"clear_queue","success":true,"data":{"steering":["a"],"followUp":["b"]}}"#,
        );
        assert_eq!(
            decoded.events,
            vec![Native::Response {
                op: 7,
                result: Ok(NativeReply {
                    handled: false,
                    cleared: vec!["a".into(), "b".into()]
                })
            }]
        );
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
            vec![Native::Settled]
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

    #[test]
    fn the_state_query_is_framed_and_its_reply_is_protocol_only() {
        let query: Value = serde_json::from_slice(&PiCodec::get_state()).unwrap();
        assert_eq!(query, json!({"id":"myrlet-state","type":"get_state"}));
        let mut codec = PiCodec::default();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"id":"myrlet-state","type":"response","command":"get_state","success":true,"data":{"sessionId":"s1"}}"#
            ),
            Decoded::default()
        );
    }

    #[test]
    fn dialogs_are_cancelled_and_notifications_ignored() {
        let mut codec = PiCodec::default();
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
