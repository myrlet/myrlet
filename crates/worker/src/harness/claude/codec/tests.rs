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
fn expired_steer_correlations_are_bounded_and_cleared_on_settlement() {
    let window = crate::harness::state::STEER_CORRELATION_WINDOW;
    let mut codec = Codec::default();
    for op in 1..=window + 1 {
        codec.encode(op, &Command::Steer("late".into())).unwrap();
    }
    assert_eq!(codec.steers.len(), window as usize);
    assert!(!codec.steers.values().any(|op| *op == 1));

    codec.round_settled();
    assert!(codec.steers.is_empty());
}

#[test]
fn round_settlement_discards_old_steer_correlation_before_the_next_round() {
    let mut codec = Codec::default();
    let old: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Steer("old".into())).unwrap()).unwrap();
    let old_uuid = old["uuid"].as_str().unwrap();
    codec.round_settled();

    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"type":"result","subtype":"success","user_message_uuids":["{old_uuid}"]}}"#
            )
        )
        .events,
        vec![Native::Settled { interrupted: false }],
        "an old Steer UUID must not consume work in the next Round"
    );

    let next: Value =
        serde_json::from_slice(&codec.encode(2, &Command::Steer("new".into())).unwrap()).unwrap();
    let next_uuid = next["uuid"].as_str().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"type":"command_lifecycle","command_uuid":"{next_uuid}","state":"queued"}}"#
            )
        )
        .events,
        vec![Native::Response {
            op: 2,
            result: Ok(NativeReply::default())
        }]
    );
    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"type":"command_lifecycle","command_uuid":"{next_uuid}","state":"started"}}"#
            )
        )
        .events,
        vec![Native::SteerConsumed { op: 2 }]
    );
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
fn result_consumes_each_remaining_steer_once_in_wire_order() {
    let mut codec = Codec::default();
    codec.steers.insert("first".into(), 1);
    codec.steers.insert("second".into(), 2);
    codec.steers.insert("done".into(), 3);
    for (uuid, state) in [("done", "completed"), ("first", "unknown")] {
        let decoded = codec.decode(&json!({
            "type": "command_lifecycle", "command_uuid": uuid, "state": state
        }));
        assert!(decoded.events.is_empty());
    }
    let decoded = codec.decode(&json!({
        "type": "result", "user_message_uuid": "first",
        "user_message_uuids": [null, "done", "first", 42, "second", "second"]
    }));
    assert_eq!(
        decoded.events,
        vec![
            Native::SteerConsumed { op: 1 },
            Native::SteerConsumed { op: 2 },
            Native::Settled { interrupted: false },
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
fn claude_ordinary_background_bash_and_monitoring_do_not_gate_settlement() {
    let mut codec = Codec::default();
    for raw in [
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg1","task_type":"local_bash"}]}"#,
        r#"{"type":"system","subtype":"task_started","task_id":"bg1","is_backgrounded":true,"task_type":"local_bash"}"#,
        r#"{"type":"system","subtype":"task_notification","task_id":"bg1","status":"completed"}"#,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"server","task_type":"local_bash","description":"dev server"},{"task_id":"tail","task_type":"local_bash","description":"tail logs"}]}"#,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#,
    ] {
        assert!(
            decode(&mut codec, raw).events.is_empty(),
            "ordinary background shell/monitoring cannot enter the child gate: {raw}"
        );
    }
}

#[test]
fn claude_tracks_only_explicit_agent_subagent_identity() {
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"bg1","task_type":"local_bash"},{"task_id":"a1","task_type":"local_agent"}]}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    // Foreground task events and generic per-task edges do not rewrite the snapshot.
    for raw in [
        r#"{"type":"system","subtype":"task_started","task_id":"fg1","is_backgrounded":false,"task_type":"local_agent"}"#,
        r#"{"type":"system","subtype":"task_started","task_id":"a1","is_backgrounded":true,"task_type":"local_agent"}"#,
        r#"{"type":"system","subtype":"task_notification","task_id":"a1","status":"completed"}"#,
    ] {
        assert!(decode(&mut codec, raw).events.is_empty(), "{raw}");
    }
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    // A delayed running edge cannot resurrect the terminal child.
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_started","task_id":"a1","is_backgrounded":true,"task_type":"local_agent"}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a2","task_type":"local_agent"}]}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
}

#[test]
fn claude_foreground_agent_moved_to_background_gates_until_terminal() {
    let mut codec = Codec::default();
    // Foreground local_agent start is excluded from the child gate while foreground.
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_started","task_id":"a-fg","is_backgrounded":false,"task_type":"local_agent"}"#
    )
    .events
    .is_empty());
    // Claude Code 2.1.352 reports a later move to background as task_updated, not a
    // second task_started.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"task_updated","task_id":"a-fg","patch":{"is_backgrounded":true}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    // The authoritative live set now retains the moved child instead of filtering it out.
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a-fg","task_type":"local_agent"}]}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"result","subtype":"success","is_error":false,"result":"PARENT"}"#
        )
        .events,
        vec![
            Native::Note {
                text: Some("PARENT".to_owned()),
                usage: None,
            },
            Native::Settled { interrupted: false },
        ]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
}

#[test]
fn claude_foreground_bash_moved_to_background_does_not_gate_settlement() {
    let mut codec = Codec::default();
    for raw in [
        r#"{"type":"system","subtype":"task_started","task_id":"fg-bash","is_backgrounded":false,"task_type":"local_bash"}"#,
        r#"{"type":"system","subtype":"task_updated","task_id":"fg-bash","patch":{"is_backgrounded":true}}"#,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"fg-bash","task_type":"local_bash"}]}"#,
    ] {
        assert!(
            decode(&mut codec, raw).events.is_empty(),
            "ordinary shell work cannot enter the child gate: {raw}"
        );
    }
}

#[test]
fn claude_post_snapshot_background_transition_waits_for_the_authoritative_live_set() {
    let mut codec = Codec::default();
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"background_tasks_changed","tasks":[]}"#
    )
    .events
    .is_empty());
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_started","task_id":"a2","is_backgrounded":false,"task_type":"local_agent"}"#
    )
    .events
    .is_empty());
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_updated","task_id":"a2","patch":{"is_backgrounded":true}}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"background_tasks_changed","tasks":[{"task_id":"a2","task_type":"local_agent"}]}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
}

#[test]
fn claude_task_updated_only_backgrounds_a_tracked_foreground_agent() {
    let mut codec = Codec::default();
    for raw in [
        r#"{"type":"system","subtype":"task_updated","task_id":"unknown","patch":{"is_backgrounded":true}}"#,
        r#"{"type":"system","subtype":"task_updated","task_id":"a1","patch":{"status":"running"}}"#,
        r#"{"type":"system","subtype":"task_started","task_id":"a1","is_backgrounded":false,"task_type":"local_agent"}"#,
        r#"{"type":"system","subtype":"task_updated","task_id":"a1","patch":{"status":"running"}}"#,
    ] {
        assert!(decode(&mut codec, raw).events.is_empty(), "{raw}");
    }
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"task_updated","task_id":"a1","patch":{"is_backgrounded":true}}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_updated","task_id":"a1","patch":{"is_backgrounded":true}}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"task_notification","task_id":"a1","status":"completed"}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
    assert!(decode(
        &mut codec,
        r#"{"type":"system","subtype":"task_updated","task_id":"a1","patch":{"is_backgrounded":true}}"#
    )
    .events
    .is_empty());
}

#[test]
fn claude_pre_snapshot_agent_fallback_ignores_generic_notifications() {
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"task_started","task_id":"a1","is_backgrounded":true,"task_type":"local_agent"}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 1 }]
    );
    for raw in [
        r#"{"type":"system","subtype":"task_started","task_id":"bg1","is_backgrounded":true,"task_type":"local_bash"}"#,
        r#"{"type":"system","subtype":"task_notification","task_id":"unknown","status":"completed"}"#,
        r#"{"type":"system","subtype":"task_notification","task_id":"bg1","status":"completed"}"#,
    ] {
        assert!(decode(&mut codec, raw).events.is_empty(), "{raw}");
    }
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"system","subtype":"task_notification","task_id":"a1","status":"completed"}"#
        )
        .events,
        vec![Native::ChildAgentsChanged { active: 0 }]
    );
}

#[test]
fn result_without_terminal_reason_settles_as_an_ordinary_result() {
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"result","subtype":"success","is_error":false,"result":""}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"result","subtype":"error_during_execution","is_error":true,"result":"because"}"#
        )
        .events,
        vec![
            Native::Note {
                text: Some("because".to_owned()),
                usage: None,
            },
            Native::Settled { interrupted: false },
        ]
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
        vec![
            Native::Note {
                text: Some("done".to_owned()),
                usage: None,
            },
            Native::Settled { interrupted: false },
        ]
    );
}

#[test]
fn result_result_owns_the_round_result_instead_of_assistant_text() {
    let mut codec = Codec::default();
    let draft = decode(
        &mut codec,
        r#"{"type":"assistant","message":{"content":[{"type":"text","text":"draft"}]}}"#,
    );
    assert_eq!(
        draft.events,
        vec![Native::Observed],
        "assistant text is Activity, not the Round Result"
    );
    let final_result = decode(
        &mut codec,
        r#"{"type":"result","subtype":"success","is_error":false,"result":"final answer"}"#,
    );
    assert_eq!(
        final_result.events,
        vec![
            Native::Note {
                text: Some("final answer".to_owned()),
                usage: None,
            },
            Native::Settled { interrupted: false },
        ]
    );

    // A result-only stream still supplies the Round Result; blank results are absent.
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"result","subtype":"success","result":"only result"}"#
        )
        .events,
        vec![
            Native::Note {
                text: Some("only result".to_owned()),
                usage: None,
            },
            Native::Settled { interrupted: false },
        ]
    );
    let mut codec = Codec::default();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"type":"result","subtype":"success","result":"   "}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
}
