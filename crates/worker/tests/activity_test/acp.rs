//! ACP parser coverage: session/update streams, tool correlation, terminal outcome, errors,
//! protocol frames and bounded output.

use protocol as p;
use serde_json::json;

use super::support::{parse, stream};
use execution::HarnessKind;

fn session_result() -> serde_json::Value {
    json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1",
        "models":{"currentModelId":"m1","availableModels":[{"modelId":"m1","name":"M1"}]}}})
}

#[test]
fn text_chunks_and_tool_updates_project_into_activity() {
    let records = [
        session_result(),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Hel"}}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"lo"}}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Edit","kind":"edit",
                "status":"pending","rawInput":{"path":"a.rs","oldText":"secret","newText":"new"}}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed",
                "content":[{"type":"content","content":{"type":"text","text":"ok"}},
                    {"type":"diff","path":"a.rs","oldText":"secret","newText":"new"}],
                "rawOutput":"raw-done"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"in_progress"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"DONE"}}}}),
        json!({"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(facts.session_id.as_deref(), Some("s1"));
    assert_eq!(facts.model.as_deref(), Some("m1"));
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
    let mut messages = std::collections::BTreeMap::new();
    for event in &events {
        if let p::ActivityData::Message(data) = &event.data {
            assert_eq!(data.role, p::MessageRole::Assistant);
            messages.insert(event.key.clone().unwrap(), data.text.clone());
        }
    }
    assert_eq!(
        messages.values().map(String::as_str).collect::<Vec<_>>(),
        ["Hello", "DONE"]
    );
    let tools: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) => Some(data),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 2, "the late in-progress update is ignored");
    assert_eq!(tools[0].status, p::ActivityStatus::Running);
    assert_eq!(
        tools[0].input,
        Some(json!({"path":"a.rs"})),
        "file bodies stay out of structured tool input"
    );
    assert_eq!(tools[1].status, p::ActivityStatus::Completed);
    assert_eq!(tools[1].name, "Edit");
    assert_eq!(tools[1].output.as_deref(), Some("raw-done"));
    assert!(
        !format!("{events:?}").contains("secret"),
        "diff bodies never enter Activity"
    );
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Lifecycle(data)
            if data.scope == p::LifecycleScope::Session && data.phase == p::LifecyclePhase::Start
    )));
}

#[test]
fn stop_reasons_map_to_terminal_outcomes() {
    for (stop, expected) in [
        ("end_turn", Some(p::RunEndOutcome::Completed)),
        ("max_tokens", Some(p::RunEndOutcome::Completed)),
        ("max_turn_requests", Some(p::RunEndOutcome::Completed)),
        ("cancelled", Some(p::RunEndOutcome::Interrupted)),
        ("refusal", Some(p::RunEndOutcome::Failed)),
        ("mystery", None),
    ] {
        let records = [
            json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"x"}}}}),
            json!({"jsonrpc":"2.0","id":5,"result":{"stopReason":stop}}),
        ];
        let (_, facts) = parse(HarnessKind::Acp, &stream(&records));
        assert_eq!(facts.end_outcome, expected, "{stop}");
    }
}

#[test]
fn a_later_turn_voids_the_previous_outcome_until_its_own_terminal_record() {
    let records = [
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one"}}}}),
        json!({"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"two"}}}}),
    ];
    let (_, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(facts.end_outcome, None);
}

#[test]
fn rpc_errors_are_activity_errors_and_only_fail_a_started_turn() {
    let rejected = [
        session_result(),
        json!({"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"prompt refused"}}),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&rejected));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text == "prompt refused"
    )));
    assert_eq!(facts.end_outcome, None, "a refused prompt started no turn");

    let failed = [
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"x"}}}}),
        json!({"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"provider failed"}}),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&failed));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text == "provider failed"
    )));
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Failed));
}

#[test]
fn handshake_and_control_responses_are_protocol_not_activity() {
    let records = [
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{}}}),
        session_result(),
        json!({"jsonrpc":"2.0","id":3,"result":{}}),
        json!({"jsonrpc":"2.0","id":4,"result":{"sessionId":"s1"}}),
        json!({"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{}}),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(facts.session_id.as_deref(), Some("s1"));
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.data, p::ActivityData::Unknown(_))),
        "protocol frames never become unknown Activity: {events:?}"
    );
}

#[test]
fn oversized_tool_output_is_bounded() {
    let oversized = format!("HEAD{}TAIL", "x".repeat(100 * 1024));
    let records = [
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Bash",
                "status":"in_progress","rawInput":{"command":"big"}}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                "status":"completed","rawOutput":oversized}}}),
    ];
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    let data = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) if data.status == p::ActivityStatus::Completed => {
                Some(data)
            }
            _ => None,
        })
        .next()
        .expect("completed tool");
    let output = data.output.as_deref().expect("output preview");
    assert!(output.len() <= p::MAX_TOOL_OUTPUT_PREVIEW_BYTES);
    assert!(output.starts_with("HEAD"));
    assert!(output.ends_with("TAIL"));
    assert_eq!(data.truncated, Some(true));
}

#[test]
fn unknown_session_updates_are_counted_without_crashing() {
    let records = [
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"future_update"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"future_update"}}}),
    ];
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    let unknown = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Unknown(data) => Some(data.count),
            _ => None,
        })
        .next_back()
        .expect("unknown update");
    assert_eq!(unknown, 2);
}
