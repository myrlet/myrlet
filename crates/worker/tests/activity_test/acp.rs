//! ACP parser coverage: session/update streams, tool correlation, terminal outcome, errors,
//! replay exclusion, protocol frames, safe tool projection and bounded streaming.

use protocol as p;
use serde_json::json;

use super::support::{parse, stream};
use execution::HarnessKind;

fn init(load_session: bool) -> serde_json::Value {
    json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
        "agentCapabilities":{"loadSession":load_session}}})
}

fn session_result() -> serde_json::Value {
    json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1",
        "models":{"currentModelId":"m1","availableModels":[{"modelId":"m1","name":"M1"}]}}})
}

fn text_update(text: &str) -> serde_json::Value {
    json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}}})
}

fn prompt_done(stop: &str, id: u64) -> serde_json::Value {
    json!({"jsonrpc":"2.0","id":id,"result":{"stopReason":stop}})
}

fn messages(events: &[execution::ActivityEvent]) -> Vec<String> {
    let mut by_key = std::collections::BTreeMap::new();
    for event in events {
        if let p::ActivityData::Message(data) = &event.data {
            by_key.insert(event.key.clone().unwrap(), data.text.clone());
        }
    }
    by_key.into_values().collect()
}

#[test]
fn text_chunks_and_tool_updates_project_into_activity() {
    let records = [
        init(false),
        session_result(),
        text_update("Hel"),
        text_update("lo"),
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
        text_update("DONE"),
        prompt_done("end_turn", 5),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(facts.session_id.as_deref(), Some("s1"));
    assert_eq!(facts.model.as_deref(), Some("m1"));
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
    assert_eq!(messages(&events), ["Hello", "DONE"]);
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
    assert_eq!(
        tools[1].output.as_deref(),
        Some("ok"),
        "structured content text wins and rawOutput cannot bypass diff filtering"
    );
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
            init(false),
            session_result(),
            text_update("x"),
            prompt_done(stop, 5),
        ];
        let (_, facts) = parse(HarnessKind::Acp, &stream(&records));
        assert_eq!(facts.end_outcome, expected, "{stop}");
    }
}

#[test]
fn a_later_turn_voids_the_previous_outcome_until_its_own_terminal_record() {
    let records = [
        init(false),
        session_result(),
        text_update("one"),
        prompt_done("end_turn", 5),
        text_update("two"),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(facts.end_outcome, None);
    assert_eq!(messages(&events), ["one", "two"]);
}

#[test]
fn rpc_errors_are_activity_errors_and_only_fail_a_started_turn() {
    let rejected = [
        init(false),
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
        init(false),
        session_result(),
        text_update("x"),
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
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","id":3,"result":{}}),
        json!({"jsonrpc":"2.0","id":9,"method":"session/request_permission","params":{}}),
        json!({"jsonrpc":"2.0","id":4,"result":{"models":{"currentModelId":"m2"}}}),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(facts.session_id.as_deref(), Some("s1"));
    assert_eq!(facts.model.as_deref(), Some("m2"));
    assert!(
        !events.iter().any(|event| matches!(
            event.data,
            p::ActivityData::Unknown(_) | p::ActivityData::Error(_)
        )),
        "protocol frames never become Activity: {events:?}"
    );
}

#[test]
fn session_load_replay_is_excluded_from_activity_and_outcome() {
    let records = [
        init(true),
        session_result(),
        text_update("one"),
        prompt_done("end_turn", 5),
        // Replay emitted by session/load before its (empty) response.
        text_update("one"),
        json!({"jsonrpc":"2.0","id":7,"result":{}}),
        text_update("two"),
        prompt_done("end_turn", 8),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(messages(&events), ["one", "two"]);
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
}

#[test]
fn replay_followed_by_rejection_or_crash_keeps_the_prior_outcome() {
    let rejected = [
        init(true),
        session_result(),
        text_update("one"),
        prompt_done("end_turn", 5),
        text_update("one"),
        json!({"jsonrpc":"2.0","id":7,"result":{}}),
        json!({"jsonrpc":"2.0","id":8,"error":{"code":-32000,"message":"refused"}}),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&rejected));
    assert_eq!(messages(&events), ["one"]);
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));

    let crashed = [
        init(true),
        session_result(),
        text_update("one"),
        prompt_done("end_turn", 5),
        text_update("one-replayed"),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&crashed));
    assert_eq!(messages(&events), ["one"]);
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
}

#[test]
fn restored_parser_keeps_the_replay_gate_and_stream_identity() {
    let first = [
        init(true),
        session_result(),
        text_update("one"),
        prompt_done("end_turn", 5),
    ];
    let mut parser = execution::ActivityParser::new(HarnessKind::Acp);
    let mut events = Vec::new();
    for record in first {
        events.extend(parser.push_line(&record.to_string()));
    }
    let state = parser.state().expect("ACP parser state");
    let facts = parser.facts().clone();
    assert!(facts.end_outcome.is_some());

    let mut restored =
        execution::ActivityParser::restored_with(HarnessKind::Acp, facts, Some(&state));
    let mut after = Vec::new();
    for record in [
        text_update("one"),
        json!({"jsonrpc":"2.0","id":7,"result":{}}),
        text_update("two"),
        prompt_done("end_turn", 8),
    ] {
        after.extend(restored.push_line(&record.to_string()));
    }
    restored.finish();
    assert_eq!(messages(&after), ["two"]);
    assert_eq!(
        after
            .iter()
            .find_map(|event| match &event.data {
                p::ActivityData::Message(_) => event.key.clone(),
                _ => None,
            })
            .as_deref(),
        Some("acp-msg-2"),
        "restored stream identity continues rather than reusing key 1"
    );
    assert_eq!(
        restored.facts().end_outcome,
        Some(p::RunEndOutcome::Completed)
    );
}

#[test]
fn metadata_updates_are_not_execution_evidence() {
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"available_commands_update","availableCommands":[]}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"current_mode_update","currentModeId":"code"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"plan","entries":[]}}}),
        json!({"jsonrpc":"2.0","id":3,"error":{"code":-32000,"message":"prompt refused"}}),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert!(!events.iter().any(|event| match &event.data {
        p::ActivityData::Message(_) | p::ActivityData::ToolCall(_) => true,
        p::ActivityData::Lifecycle(data) => data.scope == p::LifecycleScope::Turn,
        _ => false,
    }));
    assert_eq!(facts.end_outcome, None);
}

#[test]
fn updates_from_a_wrong_session_are_ignored() {
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"other",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"wrong"}}}}),
        text_update("right"),
        prompt_done("end_turn", 5),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(messages(&events), ["right"]);
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
}

#[test]
fn missing_or_invalid_stop_reason_never_manufactures_completion() {
    let missing = [
        init(false),
        session_result(),
        text_update("x"),
        json!({"jsonrpc":"2.0","id":5,"result":{}}),
    ];
    let (events, facts) = parse(HarnessKind::Acp, &stream(&missing));
    assert_eq!(facts.end_outcome, None);
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text.contains("missing stopReason")
    )));

    let invalid = [
        init(false),
        session_result(),
        text_update("x"),
        json!({"jsonrpc":"2.0","id":5,"result":{"stopReason":42}}),
    ];
    let (_, facts) = parse(HarnessKind::Acp, &stream(&invalid));
    assert_eq!(facts.end_outcome, None);
}

#[test]
fn nested_file_bodies_and_patch_text_never_enter_tool_input() {
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Edit","kind":"edit",
            "status":"in_progress","rawInput":{
                "path":"a.rs",
                "files":[{"path":"a.rs","content":"SECRET","patchText":"PATCH"}],
                "patch":"PATCH","oldText":"SECRET","newText":"SECRET",
                "nested":{"content":"SECRET","path":"nested.rs"},
                "symlink":"/etc/shadow"
            }}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"t2","title":"Edit","kind":"edit",
                "status":"in_progress","rawInput":"SECRET patch body"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed",
                "content":[{"type":"diff","path":"a.rs","oldText":"SECRET","newText":"SECRET"}],
                "rawOutput":"SECRET DIFF BODY"}}}),
    ];
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    let tools: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) => Some(data),
            _ => None,
        })
        .collect();
    let first = tools
        .iter()
        .find(|tool| tool.name == "Edit" && tool.status == p::ActivityStatus::Running)
        .expect("initial edit tool");
    assert_eq!(
        first.input,
        Some(json!({"path":"a.rs","files":[{"path":"a.rs"}]}))
    );
    let completed = tools
        .iter()
        .find(|tool| tool.status == p::ActivityStatus::Completed)
        .expect("completed edit tool");
    assert_eq!(
        completed.output, None,
        "diff-only content blocks rawOutput leakage"
    );
    assert!(
        !format!("{events:?}").contains("SECRET") && !format!("{events:?}").contains("PATCH"),
        "file bodies and patch text stay out of Activity"
    );
}

#[test]
fn oversized_tool_output_is_bounded() {
    let oversized = format!("HEAD{}TAIL", "x".repeat(100 * 1024));
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Bash","kind":"execute",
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
fn many_small_chunks_stay_bounded_and_linear() {
    let mut records = vec![init(false), session_result()];
    for _ in 0..5000 {
        records.push(text_update(&"x".repeat(1024)));
    }
    records.push(prompt_done("end_turn", 9999));
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    let message_events: Vec<_> = events
        .iter()
        .filter(|event| matches!(event.data, p::ActivityData::Message(_)))
        .collect();
    assert!(
        message_events.len() <= 12,
        "streaming updates are coalesced: {}",
        message_events.len()
    );
    let last = message_events.last().expect("final message update");
    let p::ActivityData::Message(data) = &last.data else {
        unreachable!()
    };
    assert!(data.text.len() <= p::MAX_OUTPUT_TEXT_BYTES);
    assert!(data.text.contains("truncated"));
}

#[test]
fn unknown_session_updates_are_counted_without_crashing() {
    let records = [
        init(false),
        session_result(),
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

#[test]
fn acp_completion_only_tool_does_not_fabricate_zero_duration() {
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","timestampMs":1250,"method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed",
                "rawOutput":"done"}}}),
    ];
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    let completed = events
        .iter()
        .find_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) if data.status == p::ActivityStatus::Completed => {
                Some(data)
            }
            _ => None,
        })
        .expect("completion-only tool");
    assert_eq!(completed.duration_ms, None);
}

#[test]
fn acp_completed_tool_window_evicts_oldest_and_pins_active_tools() {
    const WINDOW: usize = 256;
    let mut records = vec![
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"active","title":"Bash",
                "kind":"execute","status":"in_progress"}}}),
    ];
    for index in 0..=WINDOW {
        let id = format!("t{index}");
        records.push(json!({"jsonrpc":"2.0","timestampMs":1000 + index as i64,
            "method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call","toolCallId":id,"title":"Read",
                    "kind":"read","status":"in_progress"}}}));
        records.push(json!({"jsonrpc":"2.0","timestampMs":1001 + index as i64,
            "method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call_update","toolCallId":id,
                    "status":"completed"}}}));
    }
    // t0 is evicted after 257 completions. Late correlation-only updates must not reopen or
    // duplicate it, and a completion-only update past a full window must not create a row.
    records.push(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"tool_call_update","toolCallId":"t0",
            "status":"in_progress","title":"revived"}}}),
    );
    records.push(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"tool_call_update","toolCallId":"t0",
            "status":"completed","rawOutput":"late"}}}),
    );
    records.push(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"tool_call_update","toolCallId":"orphan-at-cap",
            "status":"completed","rawOutput":"late"}}}),
    );
    // New starts remain observable, and the active tool stays pinned across the full window.
    records.push(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"tool_call","toolCallId":"fresh","title":"Edit",
            "kind":"edit","status":"in_progress"}}}),
    );
    records.push(
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"tool_call_update","toolCallId":"active",
            "status":"completed","rawOutput":"pinned done"}}}),
    );

    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    let tools_for = |id: &str| {
        events
            .iter()
            .filter_map(|event| match &event.data {
                p::ActivityData::ToolCall(data) if event.source_id.as_deref() == Some(id) => {
                    Some(data)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let evicted = tools_for("t0");
    assert_eq!(evicted.len(), 2, "evicted terminal tool was reopened");
    assert!(
        evicted.iter().all(|data| data.output.is_none()),
        "late updates must not enrich an evicted terminal tool"
    );
    assert!(
        tools_for("orphan-at-cap").is_empty(),
        "a completion-only update past the window must not create a row"
    );
    let fresh = tools_for("fresh");
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].status, p::ActivityStatus::Running);

    let active = tools_for("active");
    assert_eq!(active.len(), 2, "the active tool stays pinned");
    assert_eq!(active[1].status, p::ActivityStatus::Completed);
    assert_eq!(active[1].output.as_deref(), Some("pinned done"));
}

#[test]
fn acp_tool_duration_uses_start_and_completion_timestamps() {
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","timestampMs":1000,"method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Edit","kind":"edit",
                "status":"in_progress"}}}),
        json!({"jsonrpc":"2.0","timestampMs":1250,"method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed",
                "rawOutput":"done"}}}),
    ];
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    let completed = events
        .iter()
        .find_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) if data.status == p::ActivityStatus::Completed => {
                Some(data)
            }
            _ => None,
        })
        .expect("completed tool");
    assert_eq!(completed.duration_ms, Some(250));
}

#[test]
fn acp_tool_duration_starts_from_a_first_in_progress_update() {
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","timestampMs":1000,"method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"in_progress"}}}),
        json!({"jsonrpc":"2.0","timestampMs":1300,"method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","status":"completed"}}}),
    ];
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    let completed = events
        .iter()
        .find_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) if data.status == p::ActivityStatus::Completed => {
                Some(data)
            }
            _ => None,
        })
        .expect("completed tool");
    assert_eq!(completed.duration_ms, Some(300));
}

#[test]
fn acp_kind_category_is_not_overwritten_by_a_later_title_only_update() {
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Bash","kind":"execute",
                "status":"pending"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","title":"Read",
                "status":"completed"}}}),
    ];
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(
        tool_categories(&events),
        vec![p::ToolCallCategory::Shell, p::ToolCallCategory::Shell],
        "a later title-only update must preserve the kind-derived category"
    );
}

#[test]
fn acp_native_kind_takes_precedence_over_an_earlier_title_category() {
    let records = [
        init(false),
        session_result(),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Bash",
                "status":"in_progress"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1","kind":"read",
                "status":"completed"}}}),
    ];
    let (events, _) = parse(HarnessKind::Acp, &stream(&records));
    assert_eq!(
        tool_categories(&events),
        vec![p::ToolCallCategory::Shell, p::ToolCallCategory::Read],
        "a native kind update replaces a title fallback category"
    );
}

fn tool_categories(events: &[execution::ActivityEvent]) -> Vec<p::ToolCallCategory> {
    events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) => data.category,
            _ => None,
        })
        .collect()
}

#[test]
fn opencode_fixture_preserves_tool_category_across_kindless_updates() {
    let (events, facts) = parse(
        HarnessKind::Acp,
        include_str!("../fixtures/acp/opencode.jsonl"),
    );
    assert_eq!(
        tool_categories(&events),
        vec![
            p::ToolCallCategory::Shell,
            p::ToolCallCategory::Shell,
            p::ToolCallCategory::Shell,
        ]
    );
    assert_eq!(
        events
            .iter()
            .filter_map(|event| match &event.data {
                p::ActivityData::ToolCall(data) => Some(data.status),
                _ => None,
            })
            .next_back(),
        Some(p::ActivityStatus::Completed)
    );
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
    assert!(!events
        .iter()
        .any(|event| matches!(event.data, p::ActivityData::Unknown(_))));
}

#[test]
fn claude_fixture_preserves_read_category_and_suppresses_provider_metadata() {
    let (events, facts) = parse(
        HarnessKind::Acp,
        include_str!("../fixtures/acp/claude.jsonl"),
    );
    assert_eq!(
        tool_categories(&events),
        vec![p::ToolCallCategory::Read, p::ToolCallCategory::Read]
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.data, p::ActivityData::Unknown(_))),
        "auth/quota notifications are not unknown Activity: {events:?}"
    );
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
}

#[test]
fn goose_fixture_classifies_meta_and_title_prefix_and_suppresses_metadata() {
    let (events, facts) = parse(
        HarnessKind::Acp,
        include_str!("../fixtures/acp/goose.jsonl"),
    );
    assert_eq!(
        tool_categories(&events),
        vec![
            p::ToolCallCategory::Shell,
            p::ToolCallCategory::Shell,
            p::ToolCallCategory::Read,
            p::ToolCallCategory::Shell,
        ],
        "goose metadata toolName and title prefix classify tools; updates preserve Shell"
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.data, p::ActivityData::Unknown(_))),
        "session_info_update and usage_update are suppressed: {events:?}"
    );
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
}

#[test]
fn codex_fixture_suppresses_metadata_and_keeps_final_message() {
    let (events, facts) = parse(
        HarnessKind::Acp,
        include_str!("../fixtures/acp/codex.jsonl"),
    );
    assert_eq!(
        tool_categories(&events),
        vec![p::ToolCallCategory::Read, p::ToolCallCategory::Read]
    );
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.data, p::ActivityData::Unknown(_))),
        "quota/usage metadata updates are suppressed: {events:?}"
    );
    assert_eq!(
        messages(&events).last().map(String::as_str),
        Some("Final answer.")
    );
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
}

#[test]
fn dsh_kimi_fixture_suppresses_metadata_and_projects_tools() {
    let (events, facts) = parse(
        HarnessKind::Acp,
        include_str!("../fixtures/acp/dsh_kimi.jsonl"),
    );
    assert_eq!(
        tool_categories(&events),
        vec![p::ToolCallCategory::Shell, p::ToolCallCategory::Shell]
    );
    assert_eq!(messages(&events), ["Working on it.", "Kimi result."]);
    assert!(
        !events
            .iter()
            .any(|event| matches!(event.data, p::ActivityData::Unknown(_))),
        "session_info_update and usage_update are suppressed: {events:?}"
    );
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
}
