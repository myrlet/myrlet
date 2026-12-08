//! Claude Code bidirectional Stream JSON (`claude -p --input-format stream-json
//! --output-format stream-json`): user messages on stdin; `result` ends each turn.
//! CLI-initiated `control_request`s are declined because no user is present.

use serde_json::{json, Value};

use super::codec::{line, text, Decoded};
use super::state::{Command, Native, Op};

#[derive(Debug, Default)]
pub struct ClaudeCodec;

impl ClaudeCodec {
    /// Claude has no native steering or queue withdrawal; the machine never asks for them.
    pub fn encode(&mut self, _op: Op, command: &Command) -> Option<Vec<u8>> {
        match command {
            Command::Prompt(message) | Command::FollowUp(message) => Some(line(&json!({
                "type": "user",
                "message": {"role": "user", "content": message},
                "parent_tool_use_id": null,
            }))),
            Command::Steer(_) | Command::ClearQueue => None,
        }
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match text(record, "type") {
            Some("result") => decoded.events.push(Native::Settled),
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
    fn user_messages_are_framed_and_unsupported_commands_are_declined() {
        let mut codec = ClaudeCodec;
        let user: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        assert_eq!(user["type"], "user");
        assert_eq!(user["message"], json!({"role":"user","content":"go"}));
        assert!(codec.encode(3, &Command::Steer("x".into())).is_none());
        assert!(codec.encode(3, &Command::ClearQueue).is_none());
    }

    #[test]
    fn result_settles_and_control_traffic_is_correlated_or_declined() {
        let mut codec = ClaudeCodec;
        assert_eq!(
            decode(&mut codec, r#"{"type":"result","subtype":"success"}"#).events,
            vec![Native::Settled]
        );
        assert!(decode(&mut codec, r#"{"type":"assistant","message":{}}"#)
            .events
            .is_empty());
        let declined = decode(
            &mut codec,
            r#"{"type":"control_request","request_id":"cli-1","request":{"subtype":"can_use_tool"}}"#,
        );
        let reply: Value = serde_json::from_slice(&declined.replies[0]).unwrap();
        assert_eq!(reply["response"]["subtype"], "error");
        assert_eq!(reply["response"]["request_id"], "cli-1");
    }
}
