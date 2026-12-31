use super::*;
use crate::harness::state::NativeReply;
use serde_json::json;

fn decode(codec: &mut Codec, raw: Value) -> Decoded {
    codec.decode(&raw)
}

fn opened(load_session: bool) -> Codec {
    let mut codec = Codec::default();
    codec
        .negotiated(&json!({
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": load_session},
        }))
        .unwrap();
    codec
        .opened(&json!({"sessionId": "s1"}), Path::new("/task"))
        .unwrap();
    codec
}

#[test]
fn acp_checkpoint_excludes_load_history_until_success() {
    let mut live = opened(true);
    live.encode(1, &Command::Prompt("first".into())).unwrap();
    live.decode(&json!({"id":1,"result":{"stopReason":"end_turn"}}));
    use crate::harness::codec::{Codec as Session, RecoveryCheckpoint};
    let checkpoint = RecoveryCheckpoint::capture(0, None, &Session::Acp(live));
    let mut replay = checkpoint.clone().into_recovery();
    let update = |text: &str| {
        json!({"method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}})
    };
    for record in [
        update("old"),
        json!({"id":2,"error":{"message":"failed"}}),
        update("old"),
        json!({"id":3,"result":{}}),
    ] {
        assert!(replay.decode(&record).is_empty());
    }
    assert_eq!(replay.decode(&update("new")), vec![Native::TurnStarted]);
    let events = replay.decode(&json!({"id":4,"result":{"stopReason":"end_turn"}}));
    assert!(matches!(&events[0], Native::Note { text: Some(text), .. } if text == "new"));

    let mut open = checkpoint.into_recovery();
    open.begin_round(true);
    assert_eq!(open.decode(&update("new")), vec![Native::TurnStarted]);
}

#[test]
fn handshake_and_prompt_framing_are_json_rpc_2() {
    let mut codec = Codec::default();
    let (_, bytes) = codec.request("initialize", Codec::initialize_params());
    assert_eq!(bytes.last(), Some(&b'\n'));
    let value: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(value["jsonrpc"], "2.0");
    assert_eq!(value["method"], "initialize");

    let mut codec = opened(false);
    let (bytes, staged) = codec.encode(2, &Command::Prompt("hi".into())).unwrap();
    assert!(!staged);
    let prompt: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(prompt["method"], "session/prompt");
    assert_eq!(prompt["params"]["sessionId"], "s1");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "hi");
    let (bytes, staged) = codec.encode(3, &Command::Interrupt).unwrap();
    assert!(!staged);
    let cancel: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(cancel["method"], "session/cancel");
    assert!(cancel.get("id").is_none());
    assert!(codec.encode(4, &Command::Steer("x".into())).is_none());
    assert!(codec.encode(5, &Command::ClearQueue).is_none());
}

#[test]
fn initialize_negotiation_validates_version_and_load_capability() {
    let mut codec = Codec::default();
    assert!(codec
        .negotiated(&json!({"protocolVersion": 2, "agentCapabilities": {}}))
        .is_err());
    assert!(codec.negotiated(&json!({"agentCapabilities": {}})).is_err());
    assert!(codec
        .negotiated(&json!({"protocolVersion": 1, "agentCapabilities": {}}))
        .is_ok());
    assert!(!codec.can_load);
    assert!(codec
        .negotiated(&json!({
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": true},
        }))
        .is_ok());
    assert!(codec.can_load);
}

#[test]
fn prompt_response_settles_and_load_capable_agent_reuses_the_saved_session() {
    let mut codec = opened(true);
    let _ = codec.encode(7, &Command::Prompt("first".into()));
    let activity = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"DONE"}}}}),
    );
    assert_eq!(activity.events, vec![Native::TurnStarted]);
    let done = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
    );
    assert_eq!(
        done.events,
        vec![
            Native::Response {
                op: 7,
                result: Ok(NativeReply::default())
            },
            Native::Note {
                text: Some("DONE".into()),
                usage: None
            },
            Native::Settled { interrupted: false }
        ]
    );
    // The next prompt is staged as session/load; replay updates do not open the turn.
    let (bytes, staged) = codec.encode(8, &Command::Prompt("second".into())).unwrap();
    assert!(staged, "session/load must not acknowledge the idle Append");
    let load: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(load["method"], "session/load");
    assert_eq!(load["params"]["sessionId"], "s1");
    assert_eq!(load["params"]["cwd"], "/task");
    let replay = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"first"}}}}),
    );
    assert!(replay.events.is_empty());
    let loaded = decode(&mut codec, json!({"jsonrpc":"2.0","id":2,"result":{}}));
    assert!(loaded.events.is_empty());
    assert_eq!(loaded.followups.len(), 1);
    assert_eq!(loaded.followups[0].0, 8);
    let prompt: Value = serde_json::from_slice(&loaded.followups[0].1).unwrap();
    assert_eq!(prompt["method"], "session/prompt");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "second");
    let done = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":3,"result":{"stopReason":"cancelled"}}),
    );
    assert_eq!(
        done.events.last(),
        Some(&Native::Settled { interrupted: true })
    );
}

#[test]
fn an_agent_without_load_session_uses_session_prompt_directly() {
    let mut codec = opened(false);
    let _ = codec.encode(1, &Command::Prompt("first".into()));
    let _ = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
    );
    let (bytes, staged) = codec.encode(2, &Command::Prompt("second".into())).unwrap();
    assert!(!staged);
    let prompt: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(prompt["method"], "session/prompt");
    assert_eq!(prompt["params"]["prompt"][0]["text"], "second");
}

#[test]
fn a_load_error_rejects_the_staged_operation_without_a_prompt() {
    let mut codec = opened(true);
    let _ = codec.encode(1, &Command::Prompt("first".into()));
    let _ = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
    );
    let (_, staged) = codec.encode(2, &Command::Prompt("second".into())).unwrap();
    assert!(staged);
    let failed = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":2,"error":{"code":-32000,"message":"load refused"}}),
    );
    assert_eq!(
        failed.events,
        vec![Native::Response {
            op: 2,
            result: Err("load refused".into())
        }]
    );
    assert!(failed.followups.is_empty());
}

#[test]
fn metadata_wrong_session_and_missing_stop_reason_are_not_success() {
    let mut codec = opened(false);
    let _ = codec.encode(5, &Command::Prompt("p".into()));
    for record in [
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"available_commands_update","availableCommands":[]}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"current_mode_update","currentModeId":"code"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"plan","entries":[]}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"other",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"x"}}}}),
    ] {
        assert!(decode(&mut codec, record).events.is_empty());
    }
    let missing = decode(&mut codec, json!({"jsonrpc":"2.0","id":1,"result":{}}));
    assert_eq!(
        missing.events,
        vec![Native::Response {
            op: 5,
            result: Err("ACP session/prompt response is missing stopReason".into())
        }],
        "a rejected/malformed prompt without evidence does not settle a Round"
    );
}

#[test]
fn agent_requests_are_declined_without_blocking() {
    let mut codec = opened(false);
    let permission = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{}}),
    );
    let reply: Value = serde_json::from_slice(&permission.replies[0]).unwrap();
    assert_eq!(reply["result"]["outcome"]["outcome"], "cancelled");
    let fs = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":10,"method":"fs/read_text_file","params":{}}),
    );
    let reply: Value = serde_json::from_slice(&fs.replies[0]).unwrap();
    assert_eq!(reply["error"]["code"], -32601);
}

#[test]
fn content_blocks_are_read_only_when_typed_as_text() {
    assert_eq!(
        content_text(&json!({"type": "text", "text": "hello"})),
        Some("hello")
    );
    assert_eq!(content_text(&json!({"type": "image", "data": "x"})), None);
}

/// Assistant text from a content block, used by tests.
#[cfg(test)]
fn content_text(block: &Value) -> Option<&str> {
    if text(block, "type") != Some("text") {
        return None;
    }
    block.get("text").and_then(Value::as_str)
}

mod output;

#[test]
fn malformed_load_responses_never_release_the_staged_prompt() {
    let mut codec = opened(true);
    codec.encode(1, &Command::Prompt("first".into())).unwrap();
    decode(
        &mut codec,
        json!({"id":1,"result":{"stopReason":"end_turn"}}),
    );
    let (_, staged) = codec.encode(2, &Command::Prompt("second".into())).unwrap();
    assert!(staged);
    for invalid in [
        json!({"id":2}),
        json!({"id":2,"result":{},"error":{"message":"ambiguous"}}),
        json!({"id":2,"error":null}),
        json!({"id":2,"method":false,"result":{}}),
        json!({"id":2,"jsonrpc":"1.0","result":{}}),
        json!({"id":2,"result":false}),
        json!({"id":2,"result":null}),
        json!({"id":2,"result":[]}),
    ] {
        assert_eq!(decode(&mut codec, invalid), Decoded::default());
    }
    let loaded = decode(&mut codec, json!({"id":2,"result":{}}));
    assert_eq!(loaded.followups.len(), 1);
    let (op, bytes) = &loaded.followups[0];
    assert_eq!(*op, 2);
    assert_eq!(
        serde_json::from_slice::<Value>(bytes).unwrap()["method"],
        "session/prompt"
    );
    assert!(decode(&mut codec, json!({"id":2,"result":{}}))
        .followups
        .is_empty());
}
