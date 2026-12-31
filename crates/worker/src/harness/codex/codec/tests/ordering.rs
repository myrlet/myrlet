use super::*;
use crate::harness::state::{Action, Machine};

/// A response for a turn whose completion arrived first must stay fenced even after the
/// bounded settled-id window no longer remembers that turn.
#[test]
fn a_delayed_start_response_cannot_revive_a_turn_past_the_settled_window() {
    let mut codec = opened();
    let mut first_id = None;
    for turn in 0..=SETTLED_TURNS {
        let start: Value = serde_json::from_slice(
            &codec
                .encode(turn as u64 + 1, &Command::Prompt(format!("turn {turn}")))
                .unwrap(),
        )
        .unwrap();
        let id = start["id"].as_i64().unwrap();
        first_id.get_or_insert(id);
        assert_eq!(
            decode(
                &mut codec,
                &format!(
                    r#"{{"method":"turn/completed","params":{{"threadId":"th1","turn":{{"id":"tu{turn}","status":"completed"}}}}}}"#
                ),
            )
            .events,
            vec![Native::Settled { interrupted: false }],
            "completion before its start response still settles the turn"
        );
    }

    // The oldest settled turn is no longer in the bounded notification window. Its start
    // response is still correlated to an old prompt, but it must not become active again.
    let late = decode(
        &mut codec,
        &format!(
            r#"{{"id":{},"result":{{"turn":{{"id":"tu0","status":"inProgress","items":[]}}}}}}"#,
            first_id.unwrap()
        ),
    );
    assert_eq!(
        late.events,
        vec![Native::Response {
            op: 1,
            result: Ok(NativeReply::default())
        }]
    );

    // A genuinely newer prompt still establishes its own turn.
    let start: Value =
        serde_json::from_slice(&codec.encode(99, &Command::Prompt("newer".into())).unwrap())
            .unwrap();
    let id = start["id"].as_i64().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"id":{id},"result":{{"turn":{{"id":"tu-new","status":"inProgress","items":[]}}}}}}"#
            ),
        )
        .events,
        vec![
            Native::Response {
                op: 99,
                result: Ok(NativeReply::default())
            },
            Native::TurnStarted
        ]
    );
}

/// A late response for turn A, arriving after turn B started, must not restore A as the
/// active turn, and must not emit start evidence for B or A.
#[test]
fn a_late_response_after_a_newer_turn_never_steals_ownership() {
    let mut codec = opened();
    let a: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Prompt("a".into())).unwrap()).unwrap();
    let a_id = a["id"].as_i64().unwrap();
    // A's notification-first start, then its completion, then B's start.
    decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuA"}}}"#,
    );
    decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuA","status":"completed"}}}"#,
    );
    let b: Value =
        serde_json::from_slice(&codec.encode(2, &Command::Prompt("b".into())).unwrap()).unwrap();
    let b_id = b["id"].as_i64().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuB"}}}"#
        )
        .events,
        vec![Native::TurnStarted]
    );
    // A's delayed success must not touch B's ownership or emit stale start evidence.
    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"id":{a_id},"result":{{"turn":{{"id":"tuA","status":"inProgress","items":[]}}}}}}"#
            ),
        )
        .events,
        vec![Native::Response {
            op: 1,
            result: Ok(NativeReply::default())
        }]
    );
    // Interrupt still targets B.
    let target: Value =
        serde_json::from_slice(&codec.encode(3, &Command::Interrupt).unwrap()).unwrap();
    assert_eq!(target["params"]["turnId"], "tuB");
    // B settles normally; the stale A response is still inert.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuB","status":"completed"}}}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
    assert!(decode(
        &mut codec,
        &format!(
            r#"{{"id":{b_id},"result":{{"turn":{{"id":"tuB","status":"inProgress","items":[]}}}}}}"#
        )
    )
    .events
    .iter()
    .all(|event| matches!(event, Native::Response { .. })));
}

/// A duplicate or late notification for a superseded turn is inert while a newer turn is
/// active, and its completion does not settle the newer turn.
#[test]
fn stale_notifications_do_not_disturb_the_active_turn() {
    let mut codec = opened();
    decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuA"}}}"#,
    );
    decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuA","status":"completed"}}}"#,
    );
    decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuB"}}}"#,
    );
    // A repeated B start, a late A start and a late A completion are all stale.
    assert!(decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuB"}}}"#
    )
    .events
    .is_empty());
    assert!(decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuA"}}}"#
    )
    .events
    .is_empty());
    assert!(decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuA","status":"completed"}}}"#
    )
    .events
    .is_empty());
    // B is still the active turn, and its own completion settles it.
    let target: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Interrupt).unwrap()).unwrap();
    assert_eq!(target["params"]["turnId"], "tuB");
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuB","status":"completed"}}}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
}

/// Codec events driven through the Machine: a delayed response for a settled turn cannot
/// resurrect it, and Close still converges on the genuinely idle execution.
#[test]
fn stale_codex_records_cannot_resurrect_a_settled_turn_in_the_machine() {
    use crate::harness::HarnessKind;
    use protocol::{CompletionPolicy, ControlOperation};

    let mut codec = opened();
    let mut machine = Machine::new(
        HarnessKind::Codex.harness().profile,
        CompletionPolicy::Manual,
    );
    // The startup prompt is issued by the Machine (which creates the Op), then the codec
    // frames it as `turn/start`; the codec's own jsonrpc id is unrelated to the Op.
    machine.start("first".into());
    let prompt = serde_json::from_slice::<Value>(
        &codec.encode(1, &Command::Prompt("first".into())).unwrap(),
    )
    .unwrap();
    let prompt_id = prompt["id"].as_i64().unwrap();
    // The startup prompt is written and its turn starts, then settles.
    for event in decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tuA"}}}"#,
    )
    .events
    {
        machine.native(event);
    }
    for event in decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tuA","status":"completed"}}}"#,
    )
    .events
    {
        machine.native(event);
    }
    // The startup prompt's ACK arrives late, after the turn it started has settled.
    let late = decode(
        &mut codec,
        &format!(
            r#"{{"id":{prompt_id},"result":{{"turn":{{"id":"tuA","status":"inProgress","items":[]}}}}}}"#
        ),
    );
    assert_eq!(
        late.events,
        vec![Native::Response {
            op: 1,
            result: Ok(NativeReply::default())
        }],
        "no start evidence is fabricated for a settled turn"
    );
    for event in late.events {
        machine.native(event);
    }
    assert!(
        machine.control_available(),
        "a stale response cannot resurrect the settled turn"
    );
    assert_eq!(machine.open_round(), None);
    // Close drains the genuinely idle execution.
    let close = protocol::TaskControlPayload {
        task_id: protocol::TaskId::new("N4B7A84A56W85H5E").unwrap(),
        request_id: "close".into(),
        operation: ControlOperation::Close,
        message: None,
        after_round: None,
    };
    assert!(machine
        .control(1, &close)
        .iter()
        .any(|action| matches!(action, Action::CloseStdin)));
}

#[test]
fn replay_ignores_blank_turn_ids_before_the_real_start_and_live_completion() {
    use crate::harness::{codec::RecoveryCodec, HarnessKind};

    let mut replay = RecoveryCodec::new(HarnessKind::Codex, Path::new("."), None, None);
    replay.decode(&json!({"id":1,"result":{}}));
    replay.decode(&json!({"id":2,"result":{"thread":{"id":"th1"}}}));
    assert!(replay
        .decode(&json!({"id":3,"result":{"turn":{"id":" "}}}))
        .is_empty());
    assert!(replay
        .decode(&json!({"method":"turn/started","params":{"threadId":"th1","turn":{"id":""}}}))
        .is_empty());
    replay.begin_round(true);
    assert_eq!(
        replay.decode(&json!({"id":3,"result":{"turn":{"id":"real"}}})),
        [Native::TurnStarted]
    );
    let mut live = replay.into_codec().unwrap();
    let interrupt = live.encode(2, &Command::Interrupt).unwrap();
    assert_eq!(
        serde_json::from_slice::<Value>(&interrupt.bytes).unwrap()["params"]["turnId"],
        "real"
    );
    let completed = json!({"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"real","status":"interrupted"}}});
    assert_eq!(
        live.decode_value(&completed).events,
        [Native::Settled { interrupted: true }]
    );
    assert!(live.decode_value(&completed).events.is_empty());
}
