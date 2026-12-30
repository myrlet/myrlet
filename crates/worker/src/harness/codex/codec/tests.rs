use super::*;

mod children;
mod ordering;
mod settlement;
mod turns;

fn decode(codec: &mut Codec, raw: &str) -> Decoded {
    codec.decode(&serde_json::from_str(raw).unwrap())
}

fn opened() -> Codec {
    let mut codec = Codec::default();
    codec.opened(&json!({"thread": {"id": "th1"}}));
    codec
}

#[test]
fn steer_consumption_pairs_by_client_message_id() {
    let mut codec = opened();
    let start: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap()).unwrap();
    let start_id = start["id"].as_i64().unwrap();
    let _ = decode(
        &mut codec,
        &format!(
            r#"{{"id":{start_id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
        ),
    );
    let steer: Value =
        serde_json::from_slice(&codec.encode(2, &Command::Steer("more".into())).unwrap()).unwrap();
    let steer_id = steer["id"].as_i64().unwrap();
    let client_id = steer["params"]["clientUserMessageId"].as_str().unwrap();
    let response = decode(
        &mut codec,
        &format!(r#"{{"id":{steer_id},"result":{{"turnId":"tu1"}}}}"#),
    );
    assert_eq!(
        response.events,
        vec![Native::Response {
            op: 2,
            result: Ok(NativeReply::default())
        }]
    );
    let item = format!(
        r#"{{"method":"item/started","params":{{"threadId":"th1","turnId":"tu1","item":{{"id":"u1","type":"userMessage","clientId":"{client_id}","content":[]}}}}}}"#
    );
    assert_eq!(
        decode(&mut codec, &item).events,
        vec![Native::SteerConsumed { op: 2 }]
    );
    // A completion of the same item is not a second consumption.
    assert!(
        decode(&mut codec, &item.replace("item/started", "item/completed"))
            .events
            .is_empty()
    );
}

#[test]
fn session_open_uses_the_unrestricted_policy_in_the_task_directory() {
    let (method, params) = Codec::open_params(Path::new("/t/task_1"), Some("m"));
    assert_eq!(method, "thread/start");
    assert_eq!(
        params,
        json!({"cwd":"/t/task_1","approvalPolicy":"never","sandbox":"danger-full-access","model":"m"})
    );
    let (method, params) = Codec::open_params(Path::new("/t/task_2"), None);
    assert_eq!(method, "thread/start");
    assert_eq!(params["cwd"], "/t/task_2");
    assert!(params.get("threadId").is_none());
}

#[test]
fn turns_are_started_and_interrupted_on_the_active_turn() {
    let mut codec = opened();
    let start: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap()).unwrap();
    assert_eq!(start["method"], "turn/start");
    assert_eq!(
        start["params"],
        json!({"threadId":"th1","input":[{"type":"text","text":"go"}]})
    );
    assert!(
        codec.encode(2, &Command::Interrupt).is_none(),
        "no turn id yet"
    );
    let id = start["id"].as_i64().unwrap();
    let decoded = decode(
        &mut codec,
        &format!(
            r#"{{"id":{id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
        ),
    );
    assert_eq!(
        decoded.events,
        vec![
            Native::Response {
                op: 1,
                result: Ok(NativeReply::default())
            },
            Native::TurnStarted
        ]
    );
    let interrupt: Value =
        serde_json::from_slice(&codec.encode(3, &Command::Interrupt).unwrap()).unwrap();
    assert_eq!(interrupt["method"], "turn/interrupt");
    assert_eq!(
        interrupt["params"],
        json!({"threadId":"th1","turnId":"tu1"})
    );
    let steer: Value =
        serde_json::from_slice(&codec.encode(4, &Command::Steer("x".into())).unwrap()).unwrap();
    assert_eq!(steer["method"], "turn/steer");
    assert_eq!(steer["params"]["expectedTurnId"], "tu1");
    assert_eq!(
        steer["params"]["input"],
        json!([{"type":"text","text":"x"}])
    );
    assert_eq!(steer["params"]["clientUserMessageId"], "myrlet-steer-4");
}

#[test]
fn only_this_threads_turn_completion_settles() {
    let mut codec = opened();
    assert!(decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"other","turn":{"id":"x","status":"completed","items":[]}}}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"interrupted","items":[]}}}"#
        )
        .events,
        vec![Native::Settled { interrupted: true }]
    );
}

#[test]
fn errors_and_server_requests_are_answered() {
    let mut codec = opened();
    let (id, _) = codec.request("thread/start", json!({}));
    let decoded = decode(
        &mut codec,
        &format!(
            r#"{{"id":{id},"error":{{"code":-32600,"message":"thread t already has an active writer"}}}}"#
        ),
    );
    assert_eq!(
        decoded.rpc,
        vec![(id, Err("thread t already has an active writer".into()))]
    );
    let approval = decode(
        &mut codec,
        r#"{"id":0,"method":"item/commandExecution/requestApproval","params":{}}"#,
    );
    let reply: Value = serde_json::from_slice(&approval.replies[0]).unwrap();
    assert_eq!(
        reply,
        json!({"jsonrpc":"2.0","id":0,"result":{"decision":"decline"}})
    );
    let input = decode(
        &mut codec,
        r#"{"id":"q","method":"item/tool/requestUserInput","params":{}}"#,
    );
    let reply: Value = serde_json::from_slice(&input.replies[0]).unwrap();
    assert_eq!(reply["error"]["code"], -32601);
    assert_eq!(reply["id"], "q");
}

#[test]
fn malformed_start_ack_does_not_open_a_round_or_consume_the_request() {
    use crate::harness::{state::Machine, HarnessKind};
    let mut codec = opened();
    let mut machine = Machine::new(
        HarnessKind::Codex.harness().profile,
        protocol::CompletionPolicy::Manual,
    );
    let start = machine.start("go".into());
    let [crate::harness::state::Action::Native { op, command }] = start.as_slice() else {
        panic!("expected prompt")
    };
    codec.encode(*op, command).unwrap();
    for raw in [
        r#"{"id":1}"#,
        r#"{"id":1,"error":false}"#,
        r#"{"id":1,"result":{},"error":{}}"#,
        r#"{"id":1,"result":false}"#,
        r#"{"id":1,"result":null}"#,
        r#"{"id":1,"result":{}}"#,
        r#"{"id":1,"result":{"turn":{"id":" "}}}"#,
    ] {
        for event in decode(&mut codec, raw).events {
            assert!(machine.native(event).is_empty());
        }
        assert_eq!(machine.open_round(), None);
    }
    let reply = decode(&mut codec, r#"{"id":1,"result":{"turn":{"id":"t"}}}"#);
    assert!(matches!(
        reply.events.as_slice(),
        [Native::Response { result: Ok(_), .. }, Native::TurnStarted]
    ));
    for event in reply.events {
        machine.native(event);
    }
    assert_eq!(machine.open_round(), Some(1));
}

#[test]
fn a_malformed_steer_result_is_not_acceptance_or_a_turn_start() {
    let mut codec = opened();
    decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"t"}}}"#,
    );
    codec.encode(7, &Command::Steer("more".into())).unwrap();
    for raw in [
        r#"{"id":1,"result":false}"#,
        r#"{"id":1,"result":{"turn":{"id":"wrong"}}}"#,
    ] {
        assert_eq!(decode(&mut codec, raw), Decoded::default());
    }
    let ack = decode(&mut codec, r#"{"id":1,"result":{"turnId":"t"}}"#);
    assert!(matches!(
        ack.events.as_slice(),
        [Native::Response {
            op: 7,
            result: Ok(_)
        }]
    ));
    codec.encode(8, &Command::Interrupt).unwrap();
    let ack = decode(&mut codec, r#"{"id":2,"result":{}}"#);
    assert!(matches!(
        ack.events.as_slice(),
        [Native::Response {
            op: 8,
            result: Ok(_)
        }]
    ));
}

#[test]
fn expired_steer_correlations_are_bounded_and_cleared_on_settlement() {
    let window = crate::harness::state::STEER_CORRELATION_WINDOW;
    let mut codec = opened();
    decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#,
    );
    for op in 1..=window + 1 {
        codec.encode(op, &Command::Steer("late".into())).unwrap();
    }
    assert_eq!(codec.steer_ids.len(), window as usize);
    assert_eq!(codec.pending.len(), window as usize);
    assert!(!codec.steer_ids.values().any(|op| *op == 1));
    assert!(!codec
        .pending
        .values()
        .any(|pending| matches!(pending, Pending::Steer(1))));

    codec.round_settled();
    assert!(codec.steer_ids.is_empty());
    assert!(!codec
        .pending
        .values()
        .any(|pending| matches!(pending, Pending::Steer(_))));
}

#[test]
fn round_settlement_clears_steers_but_preserves_delayed_start_reconciliation() {
    let mut codec = opened();
    let start: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Prompt("one".into())).unwrap()).unwrap();
    let start_id = start["id"].as_i64().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
        )
        .events,
        vec![Native::TurnStarted]
    );
    let steer: Value =
        serde_json::from_slice(&codec.encode(2, &Command::Steer("more".into())).unwrap()).unwrap();
    let steer_id = steer["id"].as_i64().unwrap();
    let client_id = steer["params"]["clientUserMessageId"].as_str().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );

    codec.round_settled();

    assert!(decode(
        &mut codec,
        &format!(r#"{{"id":{steer_id},"result":{{"turnId":"tu1"}}}}"#)
    )
    .events
    .is_empty());
    assert!(decode(
        &mut codec,
        &format!(
            r#"{{"method":"item/started","params":{{"threadId":"th1","turnId":"tu1","item":{{"type":"userMessage","clientId":"{client_id}","content":[]}}}}}}"#
        )
    )
    .events
    .is_empty());

    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"id":{start_id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
            )
        )
        .events,
        vec![Native::Response {
            op: 1,
            result: Ok(NativeReply::default())
        }],
        "the delayed prompt ACK still reconciles its own operation"
    );

    let next: Value =
        serde_json::from_slice(&codec.encode(3, &Command::Prompt("two".into())).unwrap()).unwrap();
    let next_id = next["id"].as_i64().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"id":{next_id},"result":{{"turn":{{"id":"tu2","status":"inProgress","items":[]}}}}}}"#
            )
        )
        .events,
        vec![
            Native::Response {
                op: 3,
                result: Ok(NativeReply::default())
            },
            Native::TurnStarted
        ],
        "the next Round accepts its own turn"
    );
}
