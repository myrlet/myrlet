//! Claude Code bidirectional Stream JSON (`claude -p --input-format stream-json
//! --output-format stream-json`): user messages on stdin; `result` ends each turn.
//! CLI-initiated `control_request`s are declined because no user is present.

use std::collections::HashMap;

use serde_json::{json, Value};
use uuid::Uuid;

use crate::harness::codec::{line, text, Decoded};
use crate::harness::state::{Command, Native, NativeReply, Op};

/// Capability names advertised by `system/init` for the protocol behavior this codec uses.
const CAP_MSG_LIFECYCLE: &str = "msg_lifecycle_v1";
const CAP_INTERRUPT_RECEIPT: &str = "interrupt_receipt_v1";
const CAP_INTERRUPT_CANCEL_QUEUED: &str = "interrupt_cancel_queued_v1";

#[derive(Debug, Default)]
pub struct Codec {
    /// Claude interrupt control requests awaiting their correlated `control_response` receipt.
    pending_interrupts: HashMap<String, Op>,
    /// Native steers keyed by the UUID sent on the user message.
    steers: HashMap<String, Op>,
}

impl Codec {
    /// Frame a protocol-neutral command. Running steers are ordinary stream-json user
    /// messages with an explicit `priority: "next"` and a UUID for consumption/lifecycle
    /// correlation; interrupts are native control requests with `cancel_queued: true`.
    pub fn encode(&mut self, op: Op, command: &Command) -> Option<Vec<u8>> {
        match command {
            Command::Prompt(message) => Some(line(&json!({
                "type": "user",
                "message": {"role": "user", "content": message},
                "parent_tool_use_id": null,
            }))),
            Command::Steer(message) => {
                let uuid = Uuid::new_v4().to_string();
                self.steers.insert(uuid.clone(), op);
                Some(line(&json!({
                    "type": "user",
                    "uuid": uuid,
                    "priority": "next",
                    "message": {"role": "user", "content": message},
                    "parent_tool_use_id": null,
                })))
            }
            Command::Interrupt => {
                let request_id = format!("myrlet-interrupt-{op}");
                self.pending_interrupts.insert(request_id.clone(), op);
                Some(line(&json!({
                    "type": "control_request",
                    "request_id": request_id,
                    "request": {"subtype": "interrupt", "cancel_queued": true},
                })))
            }
            Command::ClearQueue => None,
        }
    }

    pub fn decode(&mut self, record: &Value) -> Decoded {
        let mut decoded = Decoded::default();
        match text(record, "type") {
            Some("system") if text(record, "subtype") == Some("init") => {
                let capabilities: Vec<&str> = record
                    .get("capabilities")
                    .and_then(Value::as_array)
                    .map(|values| values.iter().filter_map(Value::as_str).collect())
                    .unwrap_or_default();
                decoded.events.push(Native::Capabilities {
                    steer: capabilities.contains(&CAP_MSG_LIFECYCLE),
                    interrupt: capabilities.contains(&CAP_INTERRUPT_RECEIPT)
                        && capabilities.contains(&CAP_INTERRUPT_CANCEL_QUEUED),
                });
                decoded.events.push(Native::TurnStarted);
            }
            Some("command_lifecycle") => {
                if let (Some(uuid), Some(state)) =
                    (text(record, "command_uuid"), text(record, "state"))
                {
                    match state {
                        "queued" => {
                            if let Some(op) = self.steers.get(uuid).copied() {
                                decoded.events.push(Native::Response {
                                    op,
                                    result: Ok(NativeReply::default()),
                                });
                            }
                        }
                        "started" => {
                            if let Some(op) = self.steers.remove(uuid) {
                                decoded.events.push(Native::SteerConsumed { op });
                            }
                        }
                        "cancelled" | "discarded" => {
                            if let Some(op) = self.steers.remove(uuid) {
                                decoded.events.push(Native::SteerCancelled { op });
                            }
                        }
                        "completed" => {
                            self.steers.remove(uuid);
                        }
                        _ => {}
                    }
                }
            }
            Some("result") => {
                for key in ["user_message_uuid", "user_message_uuids"] {
                    if let Some(value) = record.get(key) {
                        let uuids: Vec<&str> = match value {
                            Value::String(uuid) => vec![uuid.as_str()],
                            Value::Array(values) => {
                                values.iter().filter_map(Value::as_str).collect()
                            }
                            _ => Vec::new(),
                        };
                        for uuid in uuids {
                            if let Some(op) = self.steers.remove(uuid) {
                                decoded.events.push(Native::SteerConsumed { op });
                            }
                        }
                    }
                }
                if let Some(usage) = claude_usage(record) {
                    decoded.events.push(Native::Note {
                        text: None,
                        usage: Some(usage),
                    });
                }
                let interrupted = text(record, "terminal_reason")
                    .is_some_and(|reason| reason.starts_with("aborted"));
                decoded.events.push(Native::Settled { interrupted });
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
            Some("user") => {
                if record.get("isReplay").and_then(Value::as_bool) == Some(true) {
                    if let Some(uuid) = text(record, "uuid") {
                        if let Some(op) = self.steers.remove(uuid) {
                            decoded.events.push(Native::SteerConsumed { op });
                        }
                    }
                }
            }
            Some("control_response") => {
                if let Some(response) = record.get("response") {
                    if let Some(request_id) = text(response, "request_id") {
                        if let Some(op) = self.pending_interrupts.remove(request_id) {
                            if text(response, "subtype") != Some("success") {
                                let error = text(response, "error")
                                    .unwrap_or("interrupt control request failed")
                                    .to_owned();
                                decoded.events.push(Native::Response {
                                    op,
                                    result: Err(error),
                                });
                            } else {
                                let result = self.apply_interrupt_receipt(response, &mut decoded);
                                decoded.events.push(Native::Response { op, result });
                            }
                        }
                    }
                }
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

impl Codec {
    /// Validate a successful interrupt receipt and withdraw only when it proves every
    /// tracked queued steer was cancelled or was already consumed (removed from `steers`).
    fn apply_interrupt_receipt(
        &mut self,
        response: &Value,
        decoded: &mut Decoded,
    ) -> Result<NativeReply, String> {
        let receipt = response
            .get("response")
            .and_then(Value::as_object)
            .ok_or_else(|| "interrupt receipt is missing".to_owned())?;
        let still_queued = receipt
            .get("still_queued")
            .and_then(Value::as_array)
            .ok_or_else(|| "interrupt receipt has no still_queued array".to_owned())?;
        let still_queued: Vec<&str> = still_queued
            .iter()
            .map(Value::as_str)
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| "interrupt receipt still_queued is not a string array".to_owned())?;
        let cancelled = match receipt.get("cancelled") {
            None => Vec::new(),
            Some(value) => value
                .as_array()
                .ok_or_else(|| "interrupt receipt cancelled is not an array".to_owned())?
                .iter()
                .map(Value::as_str)
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| "interrupt receipt cancelled is not a string array".to_owned())?,
        };
        if !still_queued.is_empty() {
            return Err("interrupt receipt did not withdraw queued input".to_owned());
        }
        if let Some(missing) = self
            .steers
            .keys()
            .find(|uuid| !cancelled.contains(&uuid.as_str()))
        {
            return Err(format!(
                "interrupt receipt did not account for queued steer {missing}"
            ));
        }
        for uuid in cancelled {
            if let Some(op) = self.steers.remove(uuid) {
                decoded.events.push(Native::SteerCancelled { op });
            }
        }
        Ok(NativeReply::default())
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
        let mut codec = Codec::default();
        let user: Value =
            serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap())
                .unwrap();
        assert_eq!(user["type"], "user");
        assert_eq!(user["message"], json!({"role":"user","content":"go"}));
        let steer: Value =
            serde_json::from_slice(&codec.encode(2, &Command::Steer("now".into())).unwrap())
                .unwrap();
        assert_eq!(steer["type"], "user");
        assert_eq!(steer["priority"], "next");
        assert!(steer["uuid"]
            .as_str()
            .is_some_and(|uuid| Uuid::parse_str(uuid).is_ok()));
        let interrupt: Value =
            serde_json::from_slice(&codec.encode(3, &Command::Interrupt).unwrap()).unwrap();
        assert_eq!(interrupt["type"], "control_request");
        assert_eq!(interrupt["request"]["subtype"], "interrupt");
        assert_eq!(interrupt["request"]["cancel_queued"], true);
        assert!(codec.encode(3, &Command::ClearQueue).is_none());
    }

    #[test]
    fn init_reports_capabilities_and_turns_start() {
        let mut codec = Codec::default();
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"system","subtype":"init","capabilities":["msg_lifecycle_v1","interrupt_receipt_v1","interrupt_cancel_queued_v1"]}"#
            )
            .events,
            vec![
                Native::Capabilities {
                    steer: true,
                    interrupt: true
                },
                Native::TurnStarted,
            ]
        );
        assert_eq!(
            decode(&mut codec, r#"{"type":"system","subtype":"init"}"#).events,
            vec![
                Native::Capabilities {
                    steer: false,
                    interrupt: false
                },
                Native::TurnStarted,
            ]
        );
    }

    #[test]
    fn command_lifecycle_correlates_acceptance_and_consumption() {
        let mut codec = Codec::default();
        let encoded: Value =
            serde_json::from_slice(&codec.encode(4, &Command::Steer("steer".into())).unwrap())
                .unwrap();
        let uuid = encoded["uuid"].as_str().unwrap().to_owned();
        let queued =
            format!(r#"{{"type":"command_lifecycle","command_uuid":"{uuid}","state":"queued"}}"#);
        assert_eq!(
            decode(&mut codec, &queued).events,
            vec![Native::Response {
                op: 4,
                result: Ok(NativeReply::default())
            }]
        );
        let started =
            format!(r#"{{"type":"command_lifecycle","command_uuid":"{uuid}","state":"started"}}"#);
        assert_eq!(
            decode(&mut codec, &started).events,
            vec![Native::SteerConsumed { op: 4 }]
        );
        // A duplicate started/completed after consumption is ignored.
        assert!(decode(&mut codec, &started).events.is_empty());
    }

    #[test]
    fn result_maps_aborted_terminal_reason_and_uuids_to_consumption() {
        let mut codec = Codec::default();
        let encoded: Value =
            serde_json::from_slice(&codec.encode(5, &Command::Steer("steer".into())).unwrap())
                .unwrap();
        let uuid = encoded["uuid"].as_str().unwrap().to_owned();
        let result = format!(
            r#"{{"type":"result","subtype":"success","terminal_reason":"completed","user_message_uuids":["{uuid}"]}}"#
        );
        assert_eq!(
            decode(&mut codec, &result).events,
            vec![
                Native::SteerConsumed { op: 5 },
                Native::Settled { interrupted: false }
            ]
        );
        assert_eq!(
            decode(
                &mut codec,
                r#"{"type":"result","subtype":"error_during_execution","is_error":true,"terminal_reason":"aborted_streaming"}"#
            )
            .events,
            vec![Native::Settled { interrupted: true }]
        );
    }

    #[test]
    fn interrupt_receipt_cancels_queued_steers_and_correlates_success() {
        let mut codec = Codec::default();
        let encoded: Value =
            serde_json::from_slice(&codec.encode(6, &Command::Steer("steer".into())).unwrap())
                .unwrap();
        let uuid = encoded["uuid"].as_str().unwrap().to_owned();
        let interrupt: Value =
            serde_json::from_slice(&codec.encode(7, &Command::Interrupt).unwrap()).unwrap();
        let request_id = interrupt["request_id"].as_str().unwrap().to_owned();
        let receipt = format!(
            r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{request_id}","response":{{"still_queued":[],"cancelled":["{uuid}"]}}}}}}"#
        );
        assert_eq!(
            decode(&mut codec, &receipt).events,
            vec![
                Native::SteerCancelled { op: 6 },
                Native::Response {
                    op: 7,
                    result: Ok(NativeReply::default())
                }
            ]
        );
    }

    #[test]
    fn discarded_command_lifecycle_cancels_without_consumption() {
        let mut codec = Codec::default();
        let encoded: Value =
            serde_json::from_slice(&codec.encode(7, &Command::Steer("steer".into())).unwrap())
                .unwrap();
        let uuid = encoded["uuid"].as_str().unwrap().to_owned();
        assert_eq!(
            decode(
                &mut codec,
                &format!(
                    r#"{{"type":"command_lifecycle","command_uuid":"{uuid}","state":"queued"}}"#
                )
            )
            .events,
            vec![Native::Response {
                op: 7,
                result: Ok(NativeReply::default())
            }]
        );
        assert_eq!(
            decode(
                &mut codec,
                &format!(
                    r#"{{"type":"command_lifecycle","command_uuid":"{uuid}","state":"discarded"}}"#
                )
            )
            .events,
            vec![Native::SteerCancelled { op: 7 }]
        );
    }

    #[test]
    fn interrupt_receipt_requires_explicit_valid_and_complete_withdrawal() {
        let mut codec = Codec::default();
        let encoded: Value =
            serde_json::from_slice(&codec.encode(8, &Command::Steer("queued".into())).unwrap())
                .unwrap();
        let uuid = encoded["uuid"].as_str().unwrap().to_owned();

        let mut next_op = 9;
        let mut response_for = |codec: &mut Codec, body: &str| {
            let op = next_op;
            next_op += 1;
            let interrupt: Value =
                serde_json::from_slice(&codec.encode(op, &Command::Interrupt).unwrap()).unwrap();
            let request_id = interrupt["request_id"].as_str().unwrap();
            let raw = format!(
                r#"{{"type":"control_response","response":{{"subtype":"success","request_id":"{request_id}","response":{body}}}}}"#
            );
            let events = codec.decode(&serde_json::from_str(&raw).unwrap()).events;
            (op, events)
        };

        for body in [
            "null",
            "{}",
            r#"{"still_queued":null}"#,
            r#"{"still_queued":"none"}"#,
            r#"{"still_queued":["external"],"cancelled":[]}"#,
            r#"{"still_queued":[],"cancelled":[]}"#,
            r#"{"still_queued":[],"cancelled":"none"}"#,
        ] {
            let (op, events) = response_for(&mut codec, body);
            assert_eq!(events.len(), 1, "{body}");
            match &events[0] {
                Native::Response {
                    op: answered,
                    result,
                } => {
                    assert_eq!(*answered, op);
                    assert!(result.is_err(), "{body} must not prove withdrawal");
                }
                other => panic!("unexpected event {other:?} for {body}"),
            }
        }

        // None of the rejected receipts removed the tracked queued steer.
        let (op, events) = response_for(
            &mut codec,
            &format!(r#"{{"still_queued":[],"cancelled":["{uuid}"]}}"#),
        );
        assert_eq!(
            events,
            vec![
                Native::SteerCancelled { op: 8 },
                Native::Response {
                    op,
                    result: Ok(NativeReply::default())
                }
            ]
        );
        // With no tracked queue remaining, explicit still_queued: [] is enough.
        let (op, events) = response_for(&mut codec, r#"{"still_queued":[]}"#);
        assert_eq!(
            events,
            vec![Native::Response {
                op,
                result: Ok(NativeReply::default())
            }]
        );
    }

    #[test]
    fn result_settles_assistant_opens_and_control_traffic_is_correlated_or_declined() {
        let mut codec = Codec::default();
        assert_eq!(
            decode(&mut codec, r#"{"type":"result","subtype":"success"}"#).events,
            vec![Native::Settled { interrupted: false }]
        );
        assert_eq!(
            decode(&mut codec, r#"{"type":"assistant","message":{}}"#).events,
            vec![Native::Observed],
            "an assistant record is execution evidence and opens the Round"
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
        let mut codec = Codec::default();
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
