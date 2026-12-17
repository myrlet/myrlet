//! Claude Code bidirectional Stream JSON (`claude -p --input-format stream-json
//! --output-format stream-json`): user messages on stdin; `result` ends each turn.
//! CLI-initiated `control_request`s are declined because no user is present.

use serde_json::{json, Value};

use crate::harness::codec::{line, text, Decoded};
use crate::harness::state::{Command, Native, Op};

#[derive(Debug, Default)]
pub struct Codec;

impl Codec {
    /// Claude supports neither an active-turn follow-up nor a verified native interruption;
    /// the machine never asks for them.
    pub fn encode(&mut self, _op: Op, command: &Command) -> Option<Vec<u8>> {
        match command {
            Command::Prompt(message) => Some(line(&json!({
                "type": "user",
                "message": {"role": "user", "content": message},
                "parent_tool_use_id": null,
            }))),
            Command::FollowUp(_) | Command::Interrupt | Command::ClearQueue => None,
        }
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match text(record, "type") {
            Some("system") if text(record, "subtype") == Some("init") => {
                decoded.events.push(Native::TurnStarted)
            }
            Some("result") => {
                if let Some(usage) = claude_usage(record) {
                    decoded.events.push(Native::Note {
                        text: None,
                        usage: Some(usage),
                    });
                }
                decoded.events.push(Native::Settled { interrupted: false });
            }
            // An assistant record is the first real execution evidence when the Harness
            // produces output before any other native boundary; it opens the Round.
            Some("assistant") => {
                if let Some(text) = assistant_text(record) {
                    decoded.events.push(Native::Note {
                        text: Some(text),
                        usage: None,
                    });
                }
                decoded.events.push(Native::Observed);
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

fn assistant_text(record: &Value) -> Option<String> {
    let blocks = record.get("message")?.get("content")?.as_array()?;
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

fn claude_usage(record: &Value) -> Option<protocol::Usage> {
    let usage = record.get("usage")?.as_object()?;
    let turn = protocol::Usage {
        input_tokens: json_u64(usage, "input_tokens"),
        output_tokens: json_u64(usage, "output_tokens"),
        cache_read_tokens: json_u64(usage, "cache_read_input_tokens"),
        cache_write_tokens: json_u64(usage, "cache_creation_input_tokens"),
        reasoning_tokens: None,
    };
    (turn != protocol::Usage::default()).then_some(turn)
}

fn json_u64(obj: &serde_json::Map<String, Value>, key: &str) -> Option<u64> {
    obj.get(key).and_then(Value::as_u64)
}

#[cfg(test)]
mod tests {

    use super::*;

    fn decode(codec: &mut Codec, raw: &str) -> Decoded {
        codec.decode(&serde_json::from_str(raw).unwrap())
    }

    #[test]
    fn user_messages_are_framed_and_unsupported_commands_are_declined() {
        let mut codec = Codec;
        let user: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        assert_eq!(user["type"], "user");
        assert_eq!(user["message"], json!({"role":"user","content":"go"}));
        assert!(codec.encode(3, &Command::Interrupt).is_none());
        assert!(codec.encode(3, &Command::FollowUp("x".into())).is_none());
    }

    #[test]
    fn result_settles_assistant_opens_and_control_traffic_is_correlated_or_declined() {
        let mut codec = Codec;
        assert_eq!(
            decode(&mut codec, r#"{"type":"result","subtype":"success"}"#).events,
            vec![Native::Settled { interrupted: false }]
        );
        assert_eq!(
            decode(&mut codec, r#"{"type":"assistant","message":{}}"#).events,
            vec![Native::Observed],
            "an assistant record is execution evidence and opens the Round"
        );
        assert_eq!(
            decode(&mut codec, r#"{"type":"system","subtype":"init"}"#).events,
            vec![Native::TurnStarted]
        );
        let declined = decode(
            &mut codec,
            r#"{"type":"control_request","request_id":"cli-1","request":{"subtype":"can_use_tool"}}"#,
        );
        let reply: Value = serde_json::from_slice(&declined.replies[0]).unwrap();
        assert_eq!(reply["response"]["subtype"], "error");
        assert_eq!(reply["response"]["request_id"], "cli-1");
    }

    /// `result.usage` stays a per-turn delta on the Round Result path, not Activity.
    #[test]
    fn result_reports_its_usage_before_settlement() {
        let mut codec = Codec;
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"result","subtype":"success","usage":{"input_tokens":18,"output_tokens":234,"cache_read_input_tokens":57344,"cache_creation_input_tokens":7}}"#
            )
            .events,
            vec![
                Native::Note {
                    text: None,
                    usage: Some(protocol::Usage {
                        input_tokens: Some(18),
                        output_tokens: Some(234),
                        cache_read_tokens: Some(57344),
                        cache_write_tokens: Some(7),
                        reasoning_tokens: None,
                    }),
                },
                Native::Settled { interrupted: false }
            ]
        );
    }
}
