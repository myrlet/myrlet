//! Codex app-server parser coverage: the retained capture, errors and unknown items,
//! reasoning summaries, protocol frames, and thread-scoped run facts.

use protocol as p;
use serde_json::json;

use super::support::{parse, stream, CODEX};

#[test]
fn restored_codex_turn_scoped_observations_without_ids_stay_ungrouped() {
    let mut parser = execution::ActivityParser::restored(
        execution::HarnessKind::Codex,
        execution::RunFacts {
            model: Some("m".to_owned()),
            session_id: Some("th".to_owned()),
            turn_id: Some("current".to_owned()),
            end_outcome: None,
        },
    );
    let lines = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/completed","params":{"threadId":"th",
            "item":{"id":"missing","type":"agentMessage","text":"missing turn id"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"older",
            "item":{"id":"older","type":"agentMessage","text":"unknown turn id"}}}),
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":"th",
            "tokenUsage":{"last":{"inputTokens":10,"outputTokens":2}}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"current",
            "item":{"id":"current","type":"agentMessage","text":"current turn"}}}),
    ];
    let mut events = Vec::new();
    for line in lines {
        events.extend(parser.push_line(&line.to_string()));
    }
    let messages: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(messages, vec!["current turn"]);
    assert!(
        events
            .iter()
            .all(|event| event.source_type.as_deref() != Some("thread/tokenUsage/updated")),
        "usage is not Activity"
    );
}

#[test]
fn restored_codex_rejects_stale_turn_starts_and_accepts_the_next_turn() {
    let mut parser = execution::ActivityParser::restored(
        execution::HarnessKind::Codex,
        execution::RunFacts {
            model: Some("m".to_owned()),
            session_id: Some("th".to_owned()),
            turn_id: Some("B".to_owned()),
            end_outcome: None,
        },
    );

    // The restored turn B is still active. A late `turn/started(A)` or `turn/start` reply for
    // A must not replace it, and A's observations must stay out of Activity.
    let stale = [
        json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":"A","status":"inProgress","items":[]}}}),
        json!({"id":7,"result":{"turn":{"id":"A","status":"inProgress","items":[]}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"A",
            "item":{"id":"a","type":"agentMessage","text":"earlier turn"}}}),
    ];
    let mut events = Vec::new();
    for line in stale {
        events.extend(parser.push_line(&line.to_string()));
    }
    assert!(
        events.is_empty(),
        "stale turn observations stay out of Activity: {events:?}"
    );
    assert_eq!(parser.facts().turn_id.as_deref(), Some("B"));
    assert_eq!(parser.facts().end_outcome, None);

    // Once B completes, a response-first `turn/start` reply and its `turn/started` notification
    // register C and emit the new turn boundary; C's observations are accepted.
    let next = [
        json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"B","status":"completed","items":[]}}}),
        json!({"id":8,"result":{"turn":{"id":"C","status":"inProgress","items":[]}}}),
        json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":"C","status":"inProgress","items":[]}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"C",
            "item":{"id":"c","type":"agentMessage","text":"next turn"}}}),
    ];
    for line in next {
        events.extend(parser.push_line(&line.to_string()));
    }
    assert_eq!(parser.facts().turn_id.as_deref(), Some("C"));
    assert_eq!(parser.facts().end_outcome, None);
    assert!(
        events.iter().all(|event| !matches!(
            &event.data,
            p::ActivityData::Lifecycle(data)
                if data.scope == p::LifecycleScope::Turn
                    && data.phase == p::LifecyclePhase::Start
        )),
        "plain Turn Start is filtered from Activity"
    );
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Message(data) if data.text == "next turn"
    )));
}

#[test]
fn restored_codex_ignores_a_duplicate_completion_of_a_finished_turn() {
    let mut parser = execution::ActivityParser::restored(
        execution::HarnessKind::Codex,
        execution::RunFacts {
            model: Some("m".to_owned()),
            session_id: Some("th".to_owned()),
            turn_id: Some("B".to_owned()),
            end_outcome: None,
        },
    );
    let lines = [
        json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"B","status":"failed","items":[]}}}),
        json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":"C","status":"inProgress","items":[]}}}),
        json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"B","status":"failed","items":[]}}}),
    ];
    let mut events = Vec::new();
    for line in lines {
        events.extend(parser.push_line(&line.to_string()));
    }
    parser.finish();

    assert_eq!(parser.facts().turn_id.as_deref(), Some("C"));
    assert_eq!(
        parser.facts().end_outcome,
        None,
        "the active next turn does not inherit B's completed outcome"
    );
    let turn_ends: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(
                &event.data,
                p::ActivityData::Lifecycle(data)
                    if data.scope == p::LifecycleScope::Turn
                        && data.phase == p::LifecyclePhase::End
            )
        })
        .collect();
    assert_eq!(
        turn_ends.len(),
        1,
        "only B's substantive failed end is retained, and the duplicate emits no second"
    );
    assert_eq!(turn_ends[0].source_id.as_deref(), Some("B"));
}

#[test]
fn codex_stream_projects_turns_items_and_command_exit() {
    let (events, facts) = parse(execution::HarnessKind::Codex, CODEX);

    // Two successful turns: their plain per-step Turn start/end markers are filtered while
    // the Session boundary remains.
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event.data,
                p::ActivityData::Lifecycle(ref data)
                    if data.scope == p::LifecycleScope::Turn
                        && data.phase == p::LifecyclePhase::End
            ))
            .count(),
        0,
        "plain successful Turn Ends are filtered"
    );
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event.data,
                p::ActivityData::Lifecycle(ref data)
                    if data.scope == p::LifecycleScope::Session
                        && data.phase == p::LifecyclePhase::Start
            ))
            .count(),
        1,
        "the Session boundary is retained"
    );

    let ls = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::ToolCall(data) if data.input.as_ref().and_then(|v|v["command"].as_str()).unwrap_or_default().contains("echo hi"))
        })
        .collect::<Vec<_>>();
    assert_eq!(ls.len(), 2);
    assert!(matches!(
        &ls[1].data,
        p::ActivityData::ToolCall(data)
            if data.is_error == Some(false)
                && data.output.as_deref() == Some("hi\n")
    ));
    assert_eq!(ls[0].key, ls[1].key);

    // The second turn's command.
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::ToolCall(data) if data.input.as_ref().and_then(|v|v["command"].as_str()).unwrap_or_default().contains("echo bye")
    )));

    assert!(events.iter().any(|event| matches!(&event.data,p::ActivityData::ToolCall(data) if data.name=="fileChange" && data.status==p::ActivityStatus::Completed)));

    // The echoed startup prompt is excluded; the second user turn is projected once.
    let user_text: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::User => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        user_text,
        vec!["Now run `echo bye` with bash and reply BYE."],
        "startup prompt excluded, later user input kept"
    );

    // The latest completed agent message is the observed Round output; a turn's trailing
    // text is never projected as a separate item.
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                &event.data,
                p::ActivityData::Message(data)
                    if data.role == p::MessageRole::Assistant
                        && data.status == p::ActivityStatus::Completed
            ))
            .filter_map(|event| match &event.data {
                p::ActivityData::Message(data) => Some(data.text.as_str()),
                _ => None,
            })
            .next_back(),
        Some("BYE")
    );
    assert_eq!(facts.model.as_deref(), Some("group/deepseek"));
    assert_eq!(
        facts.session_id.as_deref(),
        Some("01a24fca-dc77-78f1-b9c6-6591bcce9dea")
    );
}

#[test]
fn codex_errors_and_unknown_item_types_are_projected_without_becoming_messages() {
    let stream = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"gpt-1"}}}),
        json!({"method":"item/completed","params":{"item":{"id":"e1","type":"error","message":"bad tool"},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"u1","type":"mystery","payload":1},"threadId":"th","turnId":"tu"}}),
        json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":"failed","items":[],"error":{"message":"turn broke"}}}}),
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":"th","turnId":"tu","tokenUsage":{"total":{"totalTokens":100,"inputTokens":100,"cachedInputTokens":40,"cacheWriteInputTokens":0,"outputTokens":2,"reasoningOutputTokens":1},"last":{"totalTokens":6,"inputTokens":10,"cachedInputTokens":4,"cacheWriteInputTokens":0,"outputTokens":2,"reasoningOutputTokens":1}}}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, facts) = parse(execution::HarnessKind::Codex, &stream);

    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text == "bad tool"
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text == "turn broke"
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(data) if data.count == 1
            && event.source_type.as_deref() == Some("mystery")
    )));
    assert_eq!(facts.session_id.as_deref(), Some("th"));
    assert_eq!(facts.model.as_deref(), Some("gpt-1"));
}

#[test]
fn codex_reasoning_has_unknown_duration_and_never_projects_lying_text() {
    let stream = [
        json!({"method":"item/completed","params":{"item":{"id":"r1","type":"reasoning","summary":[{"type":"summary_text","text":"Provider summary"}]},"threadId":"th","turnId":"tu"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Codex, &stream);
    let reasoning = events
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            // Codex exposes no reasoning duration for an item.
            assert_eq!(data.duration_ms, None);
            // Only the provider's summary text is projected, never verbatim reasoning.
            assert_eq!(data.text, None);
            assert_eq!(data.display_summary.as_deref(), Some("Provider summary"));
        }
        _ => unreachable!(),
    }
}

#[test]
fn codex_reasoning_projects_the_app_server_string_summary_and_never_raw_content() {
    // The app-server `ThreadItem` carries `summary: Array<string>`; `content` is verbatim
    // reasoning. Only the provider's summary is Activity data.
    let stream = [
        json!({"method":"item/completed","params":{"item":{"id":"r2","type":"reasoning","summary":["Plan the change","Then verify it"],"content":["secret raw reasoning"]},"threadId":"th","turnId":"tu"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Codex, &stream);
    let reasoning = events
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.text, None);
            assert_eq!(
                data.display_summary.as_deref(),
                Some("Plan the change\nThen verify it")
            );
        }
        _ => unreachable!(),
    }
    let serialized = serde_json::to_string(&reasoning.data).unwrap();
    assert!(!serialized.contains("secret raw reasoning"), "{serialized}");
}

#[test]
fn codex_empty_reasoning_is_not_emitted_as_activity() {
    let stream = [
        json!({"method":"item/started","params":{"item":{"id":"r1","type":"reasoning","summary":[],"content":[]},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"r1","type":"reasoning","summary":[],"content":["secret raw reasoning"]},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"r2","type":"reasoning","summary":[" \n\t "],"content":[]},"threadId":"th","turnId":"tu"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Codex, &stream);
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.data, p::ActivityData::Reasoning(_))),
        "empty reasoning items must not create reasoning Activity rows"
    );
}

#[test]
fn codex_known_new_item_kinds_and_notices_do_not_become_unknown() {
    let stream = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"gpt-1"}}}),
        json!({"method":"item/started","params":{"item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"inProgress","senderThreadId":"th","receiverThreadIds":["child"],"agentsStates":{}},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"c1","type":"collabAgentToolCall","tool":"spawnAgent","status":"completed","senderThreadId":"th","receiverThreadIds":["child"],"agentsStates":{}},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"d1","type":"dynamicToolCall","namespace":"ns","tool":"lookup","arguments":{"q":"x"},"status":"completed","success":true,"durationMs":5,"contentItems":[{"type":"inputText","text":"found"}]},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"f1","type":"functionCallOutput","name":"my_fn","output":[{"type":"input_text","text":"result text"}]},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"p1","type":"plan","text":"internal plan"},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"cc1","type":"contextCompaction"},"threadId":"th","turnId":"tu"}}),
        json!({"method":"thread/compacted","params":{"threadId":"th"}}),
        json!({"method":"hook/started","params":{"threadId":"th"}}),
        json!({"method":"account/updated","params":{}}),
        json!({"method":"mystery/event","params":{}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Codex, &stream);
    let unknown: Vec<_> = events
        .iter()
        .filter(|event| matches!(event.data, p::ActivityData::Unknown(_)))
        .collect();
    assert_eq!(
        unknown.len(),
        1,
        "only the truly unknown method remains Unknown: {unknown:?}"
    );
    assert_eq!(unknown[0].source_type.as_deref(), Some("mystery/event"));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::ToolCall(data)
            if data.name == "spawnAgent"
                && data.status == p::ActivityStatus::Completed
                && data.is_error == Some(false)
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::ToolCall(data)
            if data.name == "ns/lookup" && data.output.as_deref() == Some("found")
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::ToolCall(data)
            if data.name == "my_fn" && data.output.as_deref() == Some("result text")
    )));
}

#[test]
fn codex_responses_and_server_requests_never_become_activity() {
    let stream = [
        json!({"id": 1, "result": {"userAgent": "codex-cli/0.172.0"}}),
        json!({"id": 2, "result": {"thread": {"id": "th", "model": "gpt-1"}, "model": "gpt-1"}}),
        json!({"id": 3, "result": {"turn": {"id": "tu", "status": "inProgress"}}}),
        // A server-to-client request has an id and a method but no result.
        json!({"id": 4, "method": "item/tool/requestUserInput", "params": {"threadId": "th"}}),
        json!({"method": "thread/status/changed", "params": {"threadId": "th", "status": {"type": "idle"}}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, facts) = parse(execution::HarnessKind::Codex, &stream);
    super::shared::assert_no_control_activity(&events);
    assert!(events.is_empty(), "no Activity from protocol records");
    assert_eq!(facts.session_id.as_deref(), Some("th"));
    assert_eq!(facts.model.as_deref(), Some("gpt-1"));
}

#[test]
fn codex_run_facts_follow_only_the_opened_thread() {
    let lines = [
        json!({"id": 2, "result": {"thread": {"id": "th_main", "model": "m-main"}}}),
        json!({"method": "thread/started", "params": {"thread": {"id": "th_main"}}}),
        json!({"method": "turn/started", "params": {"threadId": "th_main", "turn": {"id": "tu1"}}}),
        // A nested agent opens its own thread inside the turn.
        json!({"method": "thread/started", "params": {"thread": {"id": "th_sub", "model": "m-sub"}}}),
        json!({"method": "turn/started", "params": {"threadId": "th_sub", "turn": {"id": "tu9"}}}),
        json!({"method": "item/completed", "params": {"threadId": "th_sub", "turnId": "tu9",
            "item": {"type": "agentMessage", "id": "sub_msg", "text": "nested"}}}),
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": "th_sub",
            "tokenUsage": {"last": {"inputTokens": 500, "outputTokens": 50}}}}),
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": "th_main",
            "tokenUsage": {"last": {"inputTokens": 10, "outputTokens": 2}}}}),
        json!({"method": "item/completed", "params": {"threadId": "th_main", "turnId": "tu1",
            "item": {"type": "agentMessage", "id": "main_msg", "text": "DONE"}}}),
    ]
    .map(|line| line.to_string())
    .join("\n");
    let (events, facts) = parse(execution::HarnessKind::Codex, &lines);
    assert_eq!(facts.session_id.as_deref(), Some("th_main"));
    assert_eq!(facts.model.as_deref(), Some("m-main"));
    assert!(
        events.iter().all(|event| !matches!(
            &event.data,
            p::ActivityData::Lifecycle(data)
                if data.scope == p::LifecycleScope::Turn
        )),
        "plain turn boundaries are filtered and the nested turn is not this run's"
    );
    let texts: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some(data.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["DONE".to_owned()]);
}

// --- agent-message deltas -------------------------------------------------------------
//
// `item/agentMessage/delta` only refines an agent message already opened by `item/started`.
// A delta naming any other live item, or an item this parser never started, is ignored: it
// must not change that item's status or emit a snapshot of it.

/// A delta targeting a non-message item is ignored: the command item is not re-emitted and
/// keeps its own status.
#[test]
fn codex_agent_delta_targeting_a_non_message_item_is_ignored() {
    let records = [
        json!({"method":"item/started","params":{"item":{"id":"c1","type":"commandExecution","command":"sleep 1","status":"inProgress"},"threadId":"th","turnId":"tu"}}),
        // Same item id, but the item that was started is a command, not a message.
        json!({"method":"item/agentMessage/delta","params":{"itemId":"c1","delta":"leaked text","threadId":"th","turnId":"tu"}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));

    let command_events: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::ToolCall(data) if data.input.as_ref().unwrap()["command"] == "sleep 1")
        })
        .collect();
    assert_eq!(
        command_events.len(),
        1,
        "a delta must not re-emit the command item"
    );
    assert_eq!(
        command_events[0].status,
        Some(p::ActivityStatus::Running),
        "the command keeps its own status"
    );
    assert!(
        !events.iter().any(|event| matches!(
            &event.data,
            p::ActivityData::Message(data) if data.text.contains("leaked text")
        )),
        "no message text is fabricated from a delta aimed at a command"
    );
}

/// A delta naming an item the parser never started is ignored entirely.
#[test]
fn codex_agent_delta_for_an_unknown_item_id_emits_nothing() {
    let records = [
        json!({"method":"item/agentMessage/delta","params":{"itemId":"never-started","delta":"x","threadId":"th","turnId":"tu"}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    assert!(
        events.is_empty(),
        "a delta for an unknown item yields no Activity event"
    );
}

/// Consecutive deltas accumulate into one message; each emits a snapshot carrying the text
/// so far, and the final `item/completed` carries the complete content.
#[test]
fn codex_consecutive_agent_deltas_accumulate_into_the_completed_message() {
    let records = [
        json!({"method":"item/started","params":{"item":{"id":"m1","type":"agentMessage","text":""},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"Hel","threadId":"th","turnId":"tu"}}),
        json!({"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"lo, ","threadId":"th","turnId":"tu"}}),
        json!({"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":"world","threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"m1","type":"agentMessage","text":"Hello, world"},"threadId":"th","turnId":"tu"}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    let messages: Vec<_> = events
        .into_iter()
        .filter_map(|event| match event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::Assistant => {
                Some((data.text, data.status))
            }
            _ => None,
        })
        .collect();

    // `item/started` opens the message with empty text; the three deltas then carry the
    // cumulative text, and the completed item carries the full content.
    let texts: Vec<&str> = messages.iter().map(|(text, _)| text.as_str()).collect();
    assert_eq!(
        texts,
        vec!["", "Hel", "Hello, ", "Hello, world", "Hello, world"]
    );
    assert_eq!(
        messages.last().map(|(_, status)| *status),
        Some(p::ActivityStatus::Completed),
        "the completed message is reported as completed"
    );
}

/// A message whose accumulated text exceeds the Activity text bound is bounded in the emitted
/// snapshot only; the stored text stays whole, so the completion carries the full content.
#[test]
fn codex_agent_delta_bounds_the_snapshot_but_keeps_the_complete_message() {
    let chunk = "a".repeat(40 * 1024);
    let second = "b".repeat(40 * 1024);
    let total = format!("{chunk}{second}");
    let records = [
        json!({"method":"item/started","params":{"item":{"id":"m1","type":"agentMessage","text":""},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":chunk,"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/agentMessage/delta","params":{"itemId":"m1","delta":second,"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"m1","type":"agentMessage","text":total},"threadId":"th","turnId":"tu"}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    let messages: Vec<(String, p::ActivityStatus)> = events
        .into_iter()
        .filter_map(|event| match event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::Assistant => {
                Some((data.text, data.status))
            }
            _ => None,
        })
        .collect();

    // The delta snapshot that crosses 64 KiB is bounded and marked truncated.
    let delta_snapshots: Vec<&String> = messages
        .iter()
        .filter(|(_, status)| *status == p::ActivityStatus::Running)
        .map(|(text, _)| text)
        .collect();
    assert!(!delta_snapshots.is_empty());
    assert!(
        delta_snapshots.iter().all(|text| text.len() <= 64 * 1024),
        "an emitted snapshot never exceeds the Activity text bound: {:?}",
        delta_snapshots
            .iter()
            .map(|text| text.len())
            .collect::<Vec<_>>()
    );
    assert!(
        delta_snapshots
            .iter()
            .any(|text| text.contains("[truncated")),
        "the snapshot that crosses the bound is marked truncated"
    );

    // The completed message carries the full, unbounded text.
    let completed = messages.last().expect("a completed message");
    assert_eq!(completed.1, p::ActivityStatus::Completed);
    assert_eq!(completed.0.len(), total.len());
    assert_eq!(completed.0, total);
}

#[test]
fn codex_native_item_and_notification_timing_map_to_activity() {
    let (events, _) = parse(execution::HarnessKind::Codex, CODEX);

    assert!(
        events.iter().all(|event| !matches!(
            &event.data,
            p::ActivityData::Lifecycle(data)
                if data.scope == p::LifecycleScope::Turn
        )),
        "plain per-step Turn boundaries are filtered from Activity"
    );

    let command_events: Vec<_> = events
        .iter()
        .filter(|event| matches!(
            &event.data,
            p::ActivityData::ToolCall(data)
                if data.input.as_ref().is_some_and(|input| input["command"].as_str().is_some_and(|command| command.contains("echo hi")))
        ))
        .collect();
    assert_eq!(command_events.len(), 2);
    assert!(command_events
        .iter()
        .all(|event| event.timestamp_ms == Some(1_796_635_032_847)));

    let done = events
        .iter()
        .find(|event| {
            matches!(
                &event.data,
                p::ActivityData::Message(data) if data.text == "DONE"
            )
        })
        .expect("DONE message");
    assert_eq!(done.timestamp_ms, Some(1_796_635_038_963));

    let user = events
        .iter()
        .find(|event| {
            matches!(
                &event.data,
                p::ActivityData::Message(data) if data.text.starts_with("Now run")
            )
        })
        .expect("second user message");
    assert_eq!(user.timestamp_ms, Some(1_796_635_044_974));

    // A completion snapshot without timestamps retains the started item's native time.
    let stream = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/started","params":{"threadId":"th","turnId":"t1",
            "item":{"id":"m1","type":"agentMessage","text":"","startedAtMs":100}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"t1",
            "item":{"id":"m1","type":"agentMessage","text":"done"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"t1",
            "item":{"id":"m2","type":"agentMessage","text":"completion only","completedAtMs":250}}}),
        json!({"method":"item/started","params":{"threadId":"th","turnId":"t1",
            "item":{"id":"m3","type":"agentMessage","text":"untimed","startedAtMs":-5}}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Codex, &stream);
    let timestamp_of = |text: &str| {
        events
            .iter()
            .find(|event| {
                matches!(
                    &event.data,
                    p::ActivityData::Message(data) if data.text == text
                )
            })
            .and_then(|event| event.timestamp_ms)
    };
    assert_eq!(timestamp_of("done"), Some(100));
    assert_eq!(timestamp_of("completion only"), Some(250));
    assert_eq!(timestamp_of("untimed"), None);
}
