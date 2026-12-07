//! Claude Code bidirectional Stream JSON (`claude -p --input-format stream-json
//! --output-format stream-json`): user messages and `control_request`s on stdin; `result`
//! ends each turn.

use std::collections::HashMap;

use serde_json::{json, Value};

use super::codec::{line, text, Decoded};
use super::state::{Command, Native, NativeReply, Op};

#[derive(Debug, Default)]
pub struct ClaudeCodec {
    pending: HashMap<String, Op>,
}

impl ClaudeCodec {
    /// Claude has no native steering or queue withdrawal; the machine never asks for them.
    pub fn encode(&mut self, op: Op, command: &Command) -> Option<Vec<u8>> {
        match command {
            Command::Prompt(message) | Command::FollowUp(message) => Some(line(&json!({
                "type": "user",
                "message": {"role": "user", "content": message},
                "parent_tool_use_id": null,
            }))),
            Command::Interrupt => {
                let request_id = format!("myrlet-{op}");
                self.pending.insert(request_id.clone(), op);
                Some(line(&json!({
                    "type": "control_request",
                    "request_id": request_id,
                    "request": {"subtype": "interrupt"},
                })))
            }
            Command::Steer(_) | Command::ClearQueue => None,
        }
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match text(record, "type") {
            Some("result") => decoded.events.push(Native::Settled),
            Some("control_response") => {
                let response = record.get("response").unwrap_or(&Value::Null);
                let Some(op) = text(response, "request_id").and_then(|id| self.pending.remove(id))
                else {
                    return decoded;
                };
                let result = if text(response, "subtype") == Some("success") {
                    Ok(NativeReply::default())
                } else {
                    Err(text(response, "error")
                        .unwrap_or("control request failed")
                        .to_owned())
                };
                decoded.events.push(Native::Response { op, result });
            }
            Some("control_request") => {
                // A CLI-initiated request (for example a permission prompt) is answered with
                // an explicit error so the Harness never waits for a user that is not there.
                if let Some(request_id) = text(record, "request_id") {
                    decoded.replies.push(line(&json!({
                        "type": "control_response",
                        "response": {
                            "subtype": "error",
                            "request_id": request_id,
                            "error": "Myrlet does not answer native control requests",
                        },
                    })));
                }
            }
            _ => {}
        }
        decoded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(codec: &mut ClaudeCodec, raw: &str) -> Decoded {
        codec.decode(&serde_json::from_str(raw).unwrap())
    }

    #[test]
    fn user_messages_and_interrupts_are_framed() {
        let mut codec = ClaudeCodec::default();
        let user: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        assert_eq!(user["type"], "user");
        assert_eq!(user["message"], json!({"role":"user","content":"go"}));
        let interrupt: Value =
            serde_json::from_slice(&codec.encode(2, &Command::Interrupt).unwrap()).unwrap();
        assert_eq!(
            interrupt,
            json!({"type":"control_request","request_id":"myrlet-2","request":{"subtype":"interrupt"}})
        );
        assert!(codec.encode(3, &Command::Steer("x".into())).is_none());
    }

    #[test]
    fn result_settles_and_control_traffic_is_correlated_or_declined() {
        let mut codec = ClaudeCodec::default();
        assert_eq!(
            decode(&mut codec, r#"{"type":"result","subtype":"success"}"#).events,
            vec![Native::Settled]
        );
        assert!(decode(&mut codec, r#"{"type":"assistant","message":{}}"#)
            .events
            .is_empty());
        codec.encode(4, &Command::Interrupt);
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"control_response","response":{"subtype":"success","request_id":"myrlet-4","response":{}}}"#
            )
            .events,
            vec![Native::Response { op: 4, result: Ok(NativeReply::default()) }]
        );
        let declined = decode(
            &mut codec,
            r#"{"type":"control_request","request_id":"cli-1","request":{"subtype":"can_use_tool"}}"#,
        );
        let reply: Value = serde_json::from_slice(&declined.replies[0]).unwrap();
        assert_eq!(reply["response"]["subtype"], "error");
        assert_eq!(reply["response"]["request_id"], "cli-1");
    }
}
