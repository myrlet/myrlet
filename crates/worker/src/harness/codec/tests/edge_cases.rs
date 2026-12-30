use serde_json::{json, Value};

use crate::activity::{ActivityParser, RunEndOutcome};
use crate::harness::codec::{Codec, Decoded};
use crate::harness::state::Native;
use crate::harness::HarnessKind;
use protocol::ActivityData;

const ADAPTERS: [HarnessKind; 3] = [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi];

fn encode(value: &Value) -> Vec<u8> {
    serde_json::to_vec(value).expect("serialize native record")
}

#[test]
fn malformed_utf8_and_incomplete_json_do_not_poison_adapter_decoders() {
    for kind in ADAPTERS {
        let mut codec = (kind.harness().codec)();
        for raw in [
            &b""[..],
            &b"{"[..],
            &b"{\"id\":1"[..],
            &b"\xff\xfe"[..],
            &b"{\"type\":\"assistant\",\"text\":\"\xff\"}"[..],
            &b"null"[..],
            &b"[]"[..],
        ] {
            assert_eq!(codec.decode(raw), Decoded::default(), "{kind:?}: {raw:?}");
        }

        let (record, expected) = match kind {
            HarnessKind::Claude => (
                json!({"type":"result","subtype":"success"}),
                vec![Native::Settled { interrupted: false }],
            ),
            HarnessKind::Codex => {
                let Codec::Codex(codec) = &mut codec else {
                    unreachable!()
                };
                codec.opened(&json!({"thread":{"id":"th"}}));
                (
                    json!({
                        "method":"turn/started",
                        "params":{"threadId":"th","turn":{"id":"turn"}}
                    }),
                    vec![Native::TurnStarted],
                )
            }
            HarnessKind::Pi => (json!({"type":"agent_start"}), vec![Native::TurnStarted]),
            HarnessKind::Acp => unreachable!(),
        };
        assert_eq!(
            codec.decode(&encode(&record)).events,
            expected,
            "{kind:?}: malformed records must not alter later decoding"
        );

        let mut activity = ActivityParser::new(kind);
        for raw in ["", "   ", "{", "null", "[]", "{\"type\":"] {
            assert!(activity.push_line(raw).is_empty(), "{kind:?}: {raw:?}");
        }
    }
}

#[test]
fn unknown_events_are_inert_for_protocol_and_untimed_in_activity() {
    let cases = [
        (
            HarnessKind::Claude,
            json!({"type":"future_event","timestamp":"not-a-time"}),
            json!({"type":"future_event"}),
            "future_event",
        ),
        (
            HarnessKind::Codex,
            json!({"method":"future/event","params":{"emittedAtMs":-1}}),
            json!({"method":"future/event","params":{}}),
            "future/event",
        ),
        (
            HarnessKind::Pi,
            json!({"type":"future_event","timestamp":-1}),
            json!({"type":"future_event"}),
            "future_event",
        ),
    ];

    for (kind, invalid_time, missing_time, source_type) in cases {
        let mut codec = (kind.harness().codec)();
        let mut activity = ActivityParser::new(kind);

        for (raw, expected_count) in [(invalid_time, 1), (missing_time, 2)] {
            assert_eq!(codec.decode(&encode(&raw)), Decoded::default(), "{kind:?}");
            let events = activity.push_line(&raw.to_string());
            assert_eq!(events.len(), 1, "{kind:?}");
            assert!(
                matches!(
                    &events[0].data,
                    ActivityData::Unknown(data) if data.count == expected_count
                ),
                "{kind:?}: {events:?}"
            );
            assert_eq!(events[0].source_type.as_deref(), Some(source_type));
            assert_eq!(
                events[0].timestamp_ms, None,
                "{kind:?}: missing or invalid native time must stay unknown"
            );
        }
    }
}

#[test]
fn missing_or_malformed_usage_is_not_materialized_as_zero() {
    let usage_cases = [
        None,
        Some(Value::Null),
        Some(json!({})),
        Some(json!({"input_tokens":"invalid"})),
        Some(json!({"input_tokens":-1})),
    ];

    let mut claude = Codec::Claude(crate::harness::claude::codec::Codec::default());
    for usage in &usage_cases {
        let mut record = json!({"type":"result","subtype":"success"});
        if let Some(usage) = usage {
            record["usage"] = usage.clone();
        }
        assert_eq!(
            claude.decode(&encode(&record)).events,
            vec![Native::Settled { interrupted: false }],
            "Claude usage {usage:?}"
        );
    }

    let mut codex = Codec::Codex(crate::harness::codex::codec::Codec::default());
    let Codec::Codex(ref mut codex_state) = codex else {
        unreachable!()
    };
    codex_state.opened(&json!({"thread":{"id":"th"}}));
    codex.decode(&encode(&json!({
        "method":"turn/started",
        "params":{"threadId":"th","turn":{"id":"turn"}}
    })));
    for usage in &usage_cases {
        let mut params = json!({"threadId":"th","turnId":"turn"});
        if let Some(usage) = usage {
            params["tokenUsage"] = usage.clone();
        }
        let record = json!({"method":"thread/tokenUsage/updated","params":params});
        assert!(
            codex.decode(&encode(&record)).events.is_empty(),
            "Codex usage {usage:?}"
        );
    }
    assert_eq!(
        codex
            .decode(&encode(&json!({
                "method":"turn/completed",
                "params":{"threadId":"th","turn":{"id":"turn","status":"completed"}}
            })))
            .events,
        vec![Native::Settled { interrupted: false }]
    );

    let mut pi = Codec::Pi(crate::harness::pi::codec::Codec::default());
    for usage in &usage_cases {
        let mut message = json!({
            "role":"assistant",
            "content":[{"type":"text","text":"done"}]
        });
        if let Some(usage) = usage {
            message["usage"] = usage.clone();
        }
        let record = json!({"type":"message_end","message":message});
        assert_eq!(
            pi.decode(&encode(&record)).events,
            vec![Native::Note {
                text: Some("done".to_owned()),
                usage: None,
            }],
            "Pi usage {usage:?}"
        );
    }
}

#[test]
fn missing_or_invalid_native_timestamps_stay_absent() {
    for kind in ADAPTERS {
        let records = match kind {
            HarnessKind::Claude => vec![
                (
                    json!({
                        "type":"assistant",
                        "uuid":"m",
                        "message":{"content":[{"type":"text","text":"edge"}]}
                    }),
                    None,
                ),
                (
                    json!({
                        "type":"assistant",
                        "uuid":"m",
                        "timestamp":"not-a-time",
                        "message":{"content":[{"type":"text","text":"edge"}]}
                    }),
                    None,
                ),
                (
                    json!({
                        "type":"assistant",
                        "uuid":"m",
                        "timestamp":"1970-01-01T00:00:01Z",
                        "message":{"content":[{"type":"text","text":"edge"}]}
                    }),
                    Some(1_000),
                ),
            ],
            HarnessKind::Codex => vec![
                (
                    json!({
                        "method":"item/completed",
                        "params":{"threadId":"th","turnId":"turn","item":{
                            "id":"m","type":"agentMessage","text":"edge"
                        }}
                    }),
                    None,
                ),
                (
                    json!({
                        "method":"item/completed",
                        "emittedAtMs":-1,
                        "params":{"threadId":"th","turnId":"turn","item":{
                            "id":"m","type":"agentMessage","text":"edge"
                        }}
                    }),
                    None,
                ),
                (
                    json!({
                        "method":"item/completed",
                        "emittedAtMs":1_000,
                        "params":{"threadId":"th","turnId":"turn","item":{
                            "id":"m","type":"agentMessage","text":"edge"
                        }}
                    }),
                    Some(1_000),
                ),
            ],
            HarnessKind::Pi => vec![
                (
                    json!({
                        "type":"message_end",
                        "message":{"role":"assistant","content":[
                            {"type":"text","text":"edge"}
                        ],"stopReason":"stop"}
                    }),
                    None,
                ),
                (
                    json!({
                        "type":"message_end",
                        "timestamp":-1,
                        "message":{"role":"assistant","content":[
                            {"type":"text","text":"edge"}
                        ],"stopReason":"stop"}
                    }),
                    None,
                ),
                (
                    json!({
                        "type":"message_end",
                        "timestamp":1_000,
                        "message":{"role":"assistant","content":[
                            {"type":"text","text":"edge"}
                        ],"stopReason":"stop"}
                    }),
                    Some(1_000),
                ),
            ],
            HarnessKind::Acp => unreachable!(),
        };

        for (raw, expected) in records {
            let mut activity = ActivityParser::new(kind);
            let events = activity.push_line(&raw.to_string());
            let message = events
                .iter()
                .find(|event| {
                    matches!(
                        &event.data,
                        ActivityData::Message(data) if data.text == "edge"
                    )
                })
                .unwrap_or_else(|| panic!("{kind:?}: no message in {events:?}"));
            assert_eq!(message.timestamp_ms, expected, "{kind:?}: {raw}");
        }
    }
}

#[test]
fn abrupt_eof_with_an_open_turn_clears_an_earlier_completed_outcome() {
    for kind in ADAPTERS {
        let mut activity = ActivityParser::new(kind);
        let (completed, start_next) = match kind {
            HarnessKind::Claude => (
                json!({"type":"result","subtype":"success","terminal_reason":"completed"}),
                json!({"type":"system","subtype":"init"}),
            ),
            HarnessKind::Codex => (
                json!({
                    "method":"turn/completed",
                    "params":{"threadId":"th","turn":{"id":"turn-1","status":"completed"}}
                }),
                json!({
                    "method":"turn/started",
                    "params":{"threadId":"th","turn":{"id":"turn-2"}}
                }),
            ),
            HarnessKind::Pi => (
                json!({
                    "type":"message_end",
                    "message":{"role":"assistant","content":[],"stopReason":"stop"}
                }),
                json!({"type":"agent_start"}),
            ),
            HarnessKind::Acp => unreachable!(),
        };

        activity.push_line(&completed.to_string());
        if kind == HarnessKind::Pi {
            activity.push_line(&json!({"type":"agent_settled","aborted":false}).to_string());
        }
        assert_eq!(
            activity.facts().end_outcome,
            Some(RunEndOutcome::Completed),
            "{kind:?}"
        );

        activity.push_line(&start_next.to_string());
        assert_eq!(activity.facts().end_outcome, None, "{kind:?}");
        activity.finish();
        assert_eq!(
            activity.facts().end_outcome,
            None,
            "{kind:?}: an open final turn must not inherit the prior completion"
        );
    }
}
