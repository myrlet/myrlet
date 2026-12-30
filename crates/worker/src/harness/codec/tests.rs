use std::path::Path;

use serde_json::json;

use super::*;
use crate::harness::state::Native;
use crate::harness::HarnessKind;
use protocol::Usage;

mod edge_cases;

#[test]
fn replay_requires_an_open_session_and_resumes_after_seen_rpc_ids() {
    for kind in [HarnessKind::Acp, HarnessKind::Codex] {
        let new = || RecoveryCodec::new(kind, Path::new("."), None, None);
        assert!(new().into_codec().is_none());
        let mut missing_init = new();
        missing_init.decode(&json!({"id":2,"result":{"sessionId":"s","thread":{"id":"t"}}}));
        assert!(missing_init.into_codec().is_none());
        let mut bad = new();
        bad.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
        bad.decode(&json!({"id":2,"result":{}}));
        assert!(bad.into_codec().is_none());
        let mut blank = new();
        blank.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
        blank.decode(&json!({"id":2,"result":{"sessionId":" ","thread":{"id":" "}}}));
        assert!(blank.into_codec().is_none());
        let mut replay = new();
        replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
        replay.decode(&json!({"id":2,"result":{"sessionId":"s","thread":{"id":"t"}}}));
        replay.decode(&json!({"id":12,"result":{"stopReason":"end_turn"}}));
        replay.decode(&json!({"id":7,"result":{}}));
        replay.decode(&json!({"method":"server/request", "id":99}));
        let mut live = replay.into_codec().expect("recovered session");
        let frame = live.encode(1, &Command::Prompt("next".into())).unwrap();
        let next = serde_json::from_slice::<Value>(&frame.bytes).unwrap()["id"]
            .as_i64()
            .unwrap();
        assert!(next > 12 && next < 1 << 53);
    }
}

#[test]
fn recovery_checkpoints_round_trip_each_harness_and_capabilities() {
    for kind in [
        HarnessKind::Pi,
        HarnessKind::Claude,
        HarnessKind::Codex,
        HarnessKind::Acp,
    ] {
        let codec = (kind.harness().codec)();
        let checkpoint = RecoveryCheckpoint::capture(8192, Some((true, false)), &codec);
        assert_eq!(checkpoint.offset(), 8192);
        assert_eq!(checkpoint.kind(), kind);
        assert_eq!(checkpoint.capabilities(), Some((true, false)));

        let encoded = serde_json::to_vec(&checkpoint).expect("serialize checkpoint");
        let restored: RecoveryCheckpoint =
            serde_json::from_slice(&encoded).expect("deserialize checkpoint");
        assert_eq!(restored, checkpoint);
        assert_eq!(restored.kind(), kind);
    }
}

#[test]
fn a_late_pre_restart_ack_cannot_accept_a_different_steer() {
    let mut replay = RecoveryCodec::new(HarnessKind::Codex, Path::new("."), None, None);
    replay.decode(&json!({"id":1,"result":{}}));
    replay.decode(&json!({"id":2,"result":{"thread":{"id":"t"}}}));
    replay.decode(&json!({"id":3,"result":{"turn":{"id":"turn"}}}));
    // The previous Worker wrote id 4 but no answer was present at the scan boundary.
    let mut live = replay.into_codec().unwrap();
    let request = live.encode(1, &Command::Steer("new".into())).unwrap();
    let sent: Value = serde_json::from_slice(&request.bytes).unwrap();
    let late = live.decode_value(&json!({"id":4,"result":{}}));
    assert!(late.events.is_empty());
    let refused = live.decode_value(&json!({"id":sent["id"],"error":{"message":"busy"}}));
    assert!(matches!(
        refused.events.as_slice(),
        [Native::Response {
            op: 1,
            result: Err(_)
        }]
    ));
}

#[test]
fn acp_prompt_settles_when_the_terminal_response_arrives_after_replay() {
    let mut replay = RecoveryCodec::new(HarnessKind::Acp, Path::new("."), None, None);
    replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
    replay.decode(&json!({"id":2,"result":{"sessionId":"s"}}));
    replay.decode(&json!({"method":"session/update", "params":{"sessionId":"s",
        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"answer"}}}}));
    let mut live = replay.into_codec().unwrap();
    let terminal = json!({"id":3,"result":{"stopReason":"end_turn"}});
    let events = live.decode_value(&terminal).events;
    assert!(events
        .iter()
        .any(|e| matches!(e, Native::Note {text:Some(t),..} if t == "answer")));
    assert_eq!(events.last(), Some(&Native::Settled { interrupted: false }));
    assert!(live.decode_value(&terminal).events.is_empty());
    let _ = live.encode(1, &Command::Prompt("another".into())).unwrap();
    assert!(live.decode_value(&terminal).events.is_empty());
}

#[test]
fn replay_cannot_offer_acp_control_before_the_requested_model_is_confirmed() {
    let mut replay = RecoveryCodec::new(HarnessKind::Acp, Path::new("."), Some("model"), None);
    replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
    replay.decode(&json!({"id":2,"result":{"sessionId":"s"}}));
    replay.decode(&json!({"id":3,"error":{"message":"rejected"}}));
    assert!(replay.into_codec().is_none());
}

#[test]
fn rpc_envelope_classifies_requests_notifications_responses_and_noise() {
    match rpc(&json!({
        "id": "srv-1",
        "method": "session/request_permission",
        "params": {},
    })) {
        Rpc::Request { method, id } => {
            assert_eq!(method, "session/request_permission");
            assert_eq!(id, &json!("srv-1"));
        }
        _ => panic!("a method with an id is a server request"),
    }
    assert!(matches!(
        rpc(&json!({"method": "session/update", "params": {}})),
        Rpc::Notification {
            method: "session/update"
        }
    ));
    let error = json!({"id": 7, "error": {"message": "boom"}});
    match rpc(&error) {
        Rpc::Response { id, result } => {
            assert_eq!(id, 7);
            assert_eq!(result, Err("boom"));
        }
        _ => panic!("an error record is a failed response"),
    }
    let response = json!({"id": 8, "result": {"ok": true}});
    match rpc(&response) {
        Rpc::Response { id, result } => {
            assert_eq!(id, 8);
            let result = result.expect("successful response");
            assert_eq!(result, &response["result"]);
            assert!(std::ptr::eq(result, &response["result"]));
        }
        _ => panic!("a result record is a response"),
    }
    for ignored in [
        json!({"id": "not-an-integer", "result": {}}),
        json!({"id": null, "result": {}}),
        json!({}),
    ] {
        assert!(matches!(rpc(&ignored), Rpc::Ignored), "{ignored}");
    }
}

#[test]
fn recovered_ids_stay_in_range_for_extreme_observed_bases() {
    for observed in [i64::MIN, -1, 0, 12, 1 << 52, i64::MAX] {
        let next = recovered_id_base(observed);
        assert!(next > 0, "{observed} -> {next}");
        assert!(next < 1 << 53, "{observed} -> {next}");
        assert!(next > observed.clamp(0, 1 << 52));
    }
}

#[test]
fn rpc_request_does_not_panic_when_the_id_space_is_exhausted() {
    let mut next = i64::MAX;
    let (id, bytes) = rpc_request(&mut next, "session/prompt", json!({}));
    assert_eq!(id, i64::MAX);
    assert_eq!(next, i64::MAX);
    let line = std::str::from_utf8(&bytes).expect("utf-8 frame");
    assert!(line.ends_with('\n'));
    let value: Value = serde_json::from_str(line.trim_end()).expect("json");
    assert_eq!(value["id"], json!(id));
}

#[test]
fn duplicate_acp_handshake_results_do_not_desynchronize_the_session() {
    let mut replay = RecoveryCodec::new(HarnessKind::Acp, Path::new("."), None, None);
    let init = json!({"id":1,"result":{"protocolVersion":1}});
    let session = json!({"id":2,"result":{"sessionId":"s"}});
    replay.decode(&init);
    replay.decode(&init);
    replay.decode(&session);
    replay.decode(&session);
    replay.decode(&init);
    let mut live = replay.into_codec().expect("one session");
    assert!(live.encode(1, &Command::Prompt("next".into())).is_some());
}

#[test]
fn records_before_the_model_ack_do_not_consume_the_model_gate() {
    let mut replay = RecoveryCodec::new(HarnessKind::Acp, Path::new("."), Some("model"), Some(7));
    replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
    replay.decode(&json!({"id":2,"result":{"sessionId":"s"}}));
    let early = replay.decode(&json!({"method":"session/update","params":{
        "sessionId":"s",
        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"early"}}
    }}));
    assert!(early.is_empty(), "the prompt is not open before set_model");
    assert!(replay
        .decode(&json!({"id":99,"result":{"stopReason":"end_turn"}}))
        .is_empty());
    replay.decode(&json!({"id":3,"result":{}}));
    let mut live = replay.into_codec().expect("model confirmed");
    let finished = live.decode_value(&json!({"id":4,"result":{"stopReason":"end_turn"}}));
    assert!(finished
        .events
        .iter()
        .any(|event| matches!(event, Native::Response { op: 7, .. })));
    assert_eq!(
        finished.events.last(),
        Some(&Native::Settled { interrupted: false })
    );
}

#[test]
fn round_note_is_emitted_only_with_a_text_or_usage_observation() {
    assert!(round_note(None, None).is_none());
    assert!(matches!(
        round_note(Some("done".to_owned()), None),
        Some(Native::Note {
            text: Some(_),
            usage: None
        })
    ));
    assert!(matches!(
        round_note(None, Some(Usage::default())),
        Some(Native::Note {
            text: None,
            usage: Some(_)
        })
    ));
    assert!(matches!(
        round_note(Some("done".to_owned()), Some(Usage::default())),
        Some(Native::Note {
            text: Some(_),
            usage: Some(_)
        })
    ));
}

#[test]
fn failed_or_malformed_model_ack_keeps_recovered_control_closed() {
    for response in [
        json!({"id":3,"error":{"message":"unknown model"}}),
        json!({"id":3,"result":{},"error":{"message":"ambiguous"}}),
        json!({"id":"3","result":{}}),
    ] {
        let mut replay = RecoveryCodec::new(HarnessKind::Acp, Path::new("."), Some("model"), None);
        replay.decode(&json!({"id":1,"result":{"protocolVersion":1}}));
        replay.decode(&json!({"id":2,"result":{"sessionId":"s"}}));
        replay.decode(&response);
        assert!(replay.into_codec().is_none(), "{response}");
    }
}
