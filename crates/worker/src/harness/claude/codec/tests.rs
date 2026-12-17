use super::*;

fn decode(codec: &mut Codec, raw: &str) -> Decoded {
    codec.decode(&serde_json::from_str(raw).unwrap())
}

#[test]
fn user_messages_are_framed_and_unsupported_commands_are_declined() {
    let mut codec = Codec::default();
    let user: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap()).unwrap();
    assert_eq!(user["type"], "user");
    assert_eq!(user["message"], json!({"role":"user","content":"go"}));
    let steer: Value =
        serde_json::from_slice(&codec.encode(2, &Command::Steer("now".into())).unwrap()).unwrap();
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
        serde_json::from_slice(&codec.encode(4, &Command::Steer("steer".into())).unwrap()).unwrap();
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
        serde_json::from_slice(&codec.encode(5, &Command::Steer("steer".into())).unwrap()).unwrap();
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
        serde_json::from_slice(&codec.encode(6, &Command::Steer("steer".into())).unwrap()).unwrap();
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
        serde_json::from_slice(&codec.encode(7, &Command::Steer("steer".into())).unwrap()).unwrap();
    let uuid = encoded["uuid"].as_str().unwrap().to_owned();
    assert_eq!(
        decode(
            &mut codec,
            &format!(r#"{{"type":"command_lifecycle","command_uuid":"{uuid}","state":"queued"}}"#)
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

#[test]
fn background_snapshot_and_notifications_gate_only_background_tasks() {
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg1","task_type":"local_bash"},{"task_id":"a1","task_type":"local_agent"}]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
                pending: 2,
                notification_turn: false,
            }]
    );
    // Foreground task events are excluded.
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_started","task_id":"fg1","is_backgrounded":false,"task_type":"local_bash"}"#
    )
    .events
    .is_empty());
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_notification","task_id":"fg1","status":"completed"}"#
    )
    .events
    .is_empty());
    // A background start already in the authoritative snapshot is not a second unit.
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_started","task_id":"bg1","is_backgrounded":true,"task_type":"local_bash"}"#
    )
    .events
    .is_empty());
    // The per-task notification does not clear the authoritative snapshot early.
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_notification","task_id":"bg1","status":"failed"}"#
    )
    .events
    .is_empty());
    // The empty snapshot clears both pending background tasks and remembers that a
    // closing task-notification turn is expected.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 0,
            notification_turn: true,
        }]
    );
}

#[test]
fn background_started_and_notification_fallback_without_a_snapshot() {
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"task_started","task_id":"bg2","is_backgrounded":true,"task_type":"local_agent"}"#
        )
        .events,
        vec![Native::BackgroundChanged {
                pending: 1,
                notification_turn: false,
            }]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"task_notification","task_id":"bg2","status":"completed"}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 0,
            notification_turn: true,
        }]
    );
}

#[test]
fn empty_batched_task_notification_results_do_not_end_the_turn() {
    let mut codec = Codec::default();
    assert!(decode(
        &mut codec,
        r#"{"type":"result","subtype":"success","origin":{"kind":"task-notification"},"num_turns":0,"result":""}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"result","subtype":"success","origin":{"kind":"task-notification"},"num_turns":1,"result":"done"}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
}

#[test]
fn delayed_per_task_edges_never_resurrect_an_empty_snapshot() {
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg1","task_type":"local_bash"}]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 1,
            notification_turn: false,
        }]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 0,
            notification_turn: false,
        }]
    );
    // Delayed per-task edges for the already-finished task cannot mutate the authoritative
    // snapshot or re-arm the gate.
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_started","task_id":"bg1","is_backgrounded":true,"task_type":"local_bash"}"#
    )
    .events
    .is_empty());
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_notification","task_id":"bg1","status":"completed"}"#
    )
    .events
    .is_empty());
    // A later real snapshot membership change is still authoritative.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg2","task_type":"local_bash"}]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 1,
            notification_turn: false,
        }]
    );
}

#[test]
fn task_updated_only_terminal_task_has_no_notification_tail_expectation() {
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg1","task_type":"local_bash"}]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 1,
            notification_turn: false,
        }]
    );
    // A killed/terminal background task can report only task_updated, with no notification.
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_updated","task_id":"bg1","patch":{"status":"killed"}}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 0,
            notification_turn: false,
        }]
    );
}

#[test]
fn notification_before_empty_snapshot_expects_a_closing_turn() {
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg1","task_type":"local_bash"}]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 1,
            notification_turn: false,
        }]
    );
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_notification","task_id":"bg1","status":"completed"}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 0,
            notification_turn: true,
        }]
    );
    // The final task-notification result answers the expected closing turn; a later
    // task_updated-only completion must not inherit the old expectation.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"result","subtype":"success","origin":{"kind":"task-notification"},"num_turns":1,"result":"done"}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg2","task_type":"local_bash"}]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 1,
            notification_turn: false,
        }]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#
        )
        .events,
        vec![Native::BackgroundChanged {
            pending: 0,
            notification_turn: false,
        }]
    );
}
