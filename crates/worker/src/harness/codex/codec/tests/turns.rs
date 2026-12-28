use super::*;

/// The `turn/start` response and its `turn/started` notification both establish the same
/// turn. The response is decoded first and the later duplicate notification is not new
/// evidence, and the turn settles exactly once.
#[test]
fn the_turn_start_response_precedes_and_deduplicates_the_start_notification() {
    let mut codec = opened();
    let start: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap()).unwrap();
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
        ],
        "the response is decoded before the start it corroborates"
    );
    // The later notification names the same turn: it is a duplicate, not new evidence.
    assert!(decode(
        &mut codec,
        r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
    )
    .events
    .is_empty());
    // Its completion settles exactly once.
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
    // A duplicate completion after settlement is stale.
    assert!(decode(
        &mut codec,
        r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
    )
    .events
    .is_empty());
    // A second start after settlement is a new turn, not a resurrection of the old one.
    let second: Value =
        serde_json::from_slice(&codec.encode(2, &Command::Prompt("again".into())).unwrap())
            .unwrap();
    let id = second["id"].as_i64().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"id":{id},"result":{{"turn":{{"id":"tu2","status":"inProgress","items":[]}}}}}}"#
            ),
        )
        .events,
        vec![
            Native::Response {
                op: 2,
                result: Ok(NativeReply::default())
            },
            Native::TurnStarted
        ]
    );
}

/// The notification-first order (a `turn/started` before the RPC answer) establishes the
/// turn; the delayed answer then reconciles its own prompt without emitting a second start.
#[test]
fn a_notification_first_start_is_not_repeated_by_the_response() {
    let mut codec = opened();
    let start: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap()).unwrap();
    let id = start["id"].as_i64().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
        )
        .events,
        vec![Native::TurnStarted]
    );
    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"id":{id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
            ),
        )
        .events,
        vec![Native::Response {
            op: 1,
            result: Ok(NativeReply::default())
        }],
        "the correlated answer still reconciles its prompt, without duplicate start evidence"
    );
}

/// A completion may precede the successful start response. The turn settles once, and the
/// delayed response must not resurrect it.
#[test]
fn a_completion_before_its_response_cannot_be_resurrected() {
    let mut codec = opened();
    let start: Value =
        serde_json::from_slice(&codec.encode(1, &Command::Prompt("go".into())).unwrap()).unwrap();
    let id = start["id"].as_i64().unwrap();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
        )
        .events,
        vec![Native::TurnStarted]
    );
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/completed","params":{"threadId":"th1","turn":{"id":"tu1","status":"completed"}}}"#
        )
        .events,
        vec![Native::Settled { interrupted: false }]
    );
    // The delayed successful response for the settled turn only reconciles its prompt.
    assert_eq!(
        decode(
            &mut codec,
            &format!(
                r#"{{"id":{id},"result":{{"turn":{{"id":"tu1","status":"inProgress","items":[]}}}}}}"#
            ),
        )
        .events,
        vec![Native::Response {
            op: 1,
            result: Ok(NativeReply::default())
        }],
        "a settled turn is never reactivated by its late response"
    );
    // Interrupt has no active turn to address now.
    assert!(codec.encode(3, &Command::Interrupt).is_none());
}

/// Output belongs to the active turn. A foreign turn's late item is ignored, while an item
/// with no turn id is attributed to the one turn that is provably active.
#[test]
fn notes_are_only_captured_for_the_active_turn() {
    let mut codec = opened();
    codec.encode(1, &Command::Prompt("go".into())).unwrap();
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
        )
        .events,
        vec![Native::TurnStarted]
    );

    let note = |text: &str| Native::Note {
        text: Some(text.to_owned()),
        usage: None,
    };
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"tu1","item":{"type":"agentMessage","text":"current"}}}"#
        )
        .events,
        vec![note("current")]
    );
    assert!(decode(
        &mut codec,
        r#"{"method":"item/completed","params":{"threadId":"th1","turnId":"older","item":{"type":"agentMessage","text":"stale"}}}"#
    )
    .events
    .is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"item/completed","params":{"threadId":"th1","item":{"type":"agentMessage","text":"ungrouped-id"}}}"#
        )
        .events,
        vec![note("ungrouped-id")],
        "the active turn is the only possible owner when the id is absent"
    );
}

/// Usage is Round Result data: only the active turn's `last` delta is reported, with
/// cached input removed from `inputTokens`. Earlier-turn and pre-start updates are ignored.
#[test]
fn usage_is_reported_only_for_the_active_turn() {
    let usage = |turn: Option<&str>| {
        let mut params = json!({
            "threadId": "th1",
            "tokenUsage": {"last": {
                "inputTokens": 10,
                "cachedInputTokens": 4,
                "outputTokens": 2,
                "cacheWriteInputTokens": 3,
                "reasoningOutputTokens": 1,
            }},
        });
        if let Some(turn) = turn {
            params["turnId"] = json!(turn);
        }
        json!({"method": "thread/tokenUsage/updated", "params": params}).to_string()
    };
    let mut codec = opened();
    assert!(decode(&mut codec, &usage(Some("tu1"))).events.is_empty());
    assert_eq!(
        decode(
            &mut codec,
            r#"{"method":"turn/started","params":{"threadId":"th1","turn":{"id":"tu1"}}}"#
        )
        .events,
        vec![Native::TurnStarted]
    );
    assert!(decode(&mut codec, &usage(Some("older"))).events.is_empty());
    let expected = protocol::Usage {
        input_tokens: Some(6),
        output_tokens: Some(2),
        cache_read_tokens: Some(4),
        cache_write_tokens: Some(3),
        reasoning_tokens: Some(1),
    };
    assert_eq!(
        decode(&mut codec, &usage(Some("tu1"))).events,
        vec![Native::Note {
            text: None,
            usage: Some(expected),
        }]
    );
    assert_eq!(
        decode(&mut codec, &usage(None)).events,
        vec![Native::Note {
            text: None,
            usage: Some(expected),
        }],
        "a missing turn id belongs to the one active turn"
    );
}
