//! Pi `--mode rpc` parser coverage: the retained capture, message roles, reasoning blocks,
//! protocol records, and tool completion-only observations. The final-turn outcome lives in
//! `pi_outcome`.

use protocol as p;
use serde_json::json;

use super::support::{parse, stream, PI};

#[test]
fn pi_stream_reconciles_tool_representations_and_counts_completed_edits() {
    let (events, facts) = parse(execution::HarnessKind::Pi, PI);

    // Session and Agent boundaries remain; plain per-step Turn boundaries are filtered.
    for scope in [p::LifecycleScope::Session, p::LifecycleScope::Agent] {
        assert!(events.iter().any(|event| matches!(
            event.data,
            p::ActivityData::Lifecycle(ref data) if data.scope == scope
        )));
    }
    assert!(events.iter().all(|event| !matches!(
        event.data,
        p::ActivityData::Lifecycle(ref data) if data.scope == p::LifecycleScope::Turn
    )));

    // Bash runs in both turns; the assistant tool block, `tool_execution_*` and the
    // `toolResult` message all collapse onto one row per call.
    for command in ["echo hi", "echo bye"] {
        let runs: Vec<_> = events
            .iter()
            .filter(|event| {
                matches!(&event.data, p::ActivityData::ToolCall(data) if data.input.as_ref().unwrap()["command"] == command)
            })
            .collect();
        assert!(!runs.is_empty(), "{command}");
        let key = runs[0].key.clone();
        assert!(runs.iter().all(|event| event.key == key), "{command}");
        assert!(runs.iter().any(|event| matches!(
            &event.data,
            p::ActivityData::ToolCall(data)
                if data.status == p::ActivityStatus::Completed
                    && data.is_error == Some(false)
                    && data.duration_ms.is_some()
        )));
    }

    // The native text delta stream coalesces into one completed assistant message per turn.
    let completed_assistant: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data)
                if data.role == p::MessageRole::Assistant
                    && data.status == p::ActivityStatus::Completed =>
            {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert!(
        completed_assistant.contains(&"DONE"),
        "{completed_assistant:?}"
    );
    assert!(
        completed_assistant.contains(&"BYE"),
        "{completed_assistant:?}"
    );

    // The echoed startup prompt is excluded; later user input is projected once.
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
        "startup prompt excluded, later input kept"
    );

    // A `toolResult` message is a tool completion, never a user message or an unknown.
    assert!(!events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(_) if event.source_type.as_deref() == Some("message")
    )));
    assert!(
        !events.iter().any(|event| matches!(
            &event.data,
            p::ActivityData::Unknown(_) if matches!(
                event.source_type.as_deref(),
                Some("response") | Some("queue_update") | Some("extension_ui_request")
            )
        )),
        "protocol records are not Activity"
    );

    // The latest completed assistant message across turns is the observed Round output.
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
    // The session id comes from the `get_state` reply.
    assert_eq!(
        facts.session_id.as_deref(),
        Some("01a24fcf-8abe-735a-99b6-64a53747ad2e")
    );
}

#[test]
fn pi_message_roles_follow_the_native_role_and_the_startup_prompt_is_excluded() {
    // Synthetic Pi-shaped JSONL: the echoed startup prompt (excluded), a streamed assistant
    // reply with text deltas, a later genuine user turn, a system snapshot, and end-only
    // messages that supply the Summary.
    let stream = [
        json!({"type": "session", "version": 3, "id": "s-role", "cwd": "/work"}),
        json!({"type": "agent_start"}),
        json!({"type": "turn_start"}),
        json!({"type": "message_start", "message": {"role": "user"}}),
        json!({"type": "message_update", "message": {"role": "user", "content": [{"type": "text", "text": "Please update notes.txt."}]}}),
        json!({"type": "message_end", "message": {"role": "user", "content": [{"type": "text", "text": "Please update notes.txt."}]}}),
        json!({"type": "message_start", "message": {"role": "assistant"}}),
        json!({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_start", "contentIndex": 0}}),
        json!({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "Drafting "}}),
        json!({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "the change."}}),
        json!({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_end", "contentIndex": 0, "content": "Drafting the change."}}),
        json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "Drafting the change."}], "model": "pi-synthetic-model", "usage": {"input": 10, "output": 4, "cacheRead": 0, "cacheWrite": 0}}}),
        json!({"type": "turn_end"}),
        json!({"type": "turn_start"}),
        json!({"type": "message_start", "message": {"role": "user"}}),
        json!({"type": "message_end", "message": {"role": "user", "content": [{"type": "text", "text": "Follow-up question."}]}}),
        json!({"type": "message_end", "message": {"role": "system", "content": [{"type": "text", "text": "Context loaded."}]}}),
        json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "All done."}], "model": "pi-synthetic-model"}}),
        json!({"type": "message_end", "message": {"role": "user", "content": [{"type": "text", "text": "Thanks."}]}}),
        json!({"type": "turn_end"}),
        json!({"type": "agent_end", "messages": []}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);

    let roles = |text: &str| {
        events
            .iter()
            .filter_map(|event| match &event.data {
                p::ActivityData::Message(data) if data.text == text => Some(data.role),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // The first user message (the startup prompt) is not an Activity item at all.
    assert!(
        !events.iter().any(|event| matches!(
            &event.data,
            p::ActivityData::Message(data) if data.text.contains("Please update")
        )),
        "the echoed startup prompt is excluded"
    );

    // Native text deltas and the final snapshot reuse one key; the running delta and the
    // completed snapshot both carry the assistant role. The tailer keeps one row per key.
    assert_eq!(
        roles("Drafting "),
        vec![p::MessageRole::Assistant],
        "a streamed assistant delta"
    );
    let final_message_text: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::Message(data) if data.text == "Drafting the change.")
        })
        .collect();
    assert!(!final_message_text.is_empty());
    assert_eq!(
        final_message_text.last().unwrap().status,
        Some(p::ActivityStatus::Completed),
        "the final snapshot supersedes the delta on the same item"
    );
    assert!(
        final_message_text
            .iter()
            .all(|event| event.key == final_message_text[0].key),
        "every observation of one block shares a key"
    );

    // Later genuine user input and the system role keep their native role.
    assert_eq!(roles("Context loaded."), vec![p::MessageRole::System]);
    assert_eq!(roles("Follow-up question."), vec![p::MessageRole::User]);
    assert_eq!(roles("All done."), vec![p::MessageRole::Assistant]);
    assert_eq!(roles("Thanks."), vec![p::MessageRole::User]);

    // Only a complete assistant message is the observed Round output; the earlier turn's text
    // is not carried forward.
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
        Some("All done.")
    );
}

#[test]
fn pi_empty_thinking_does_not_emit_reasoning_activity() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"secret raw reasoning"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_end","contentIndex":0,"content":"secret raw reasoning"}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","thinking":"secret raw reasoning"}],"stopReason":"stop"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let reasoning: Vec<_> = events
        .into_iter()
        .filter(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .collect();
    assert!(
        reasoning.is_empty(),
        "empty thinking must not create a reasoning Activity row: {reasoning:?}"
    );
}

#[test]
fn pi_non_empty_thinking_summary_is_preserved_without_raw_reasoning() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
        json!({"type":"message_update","message":{"role":"assistant","content":[{"type":"thinking","thinking":"secret raw reasoning","summary":"Plan the change","durationMs":840}]}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","thinking":"secret raw reasoning","summary":"Plan the change","durationMs":840}],"stopReason":"stop"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let reasoning: Vec<_> = events
        .iter()
        .filter(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .collect();
    assert!(!reasoning.is_empty(), "a non-empty summary is visible");
    let last = reasoning.last().unwrap();
    match &last.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.text, None);
            assert_eq!(data.display_summary.as_deref(), Some("Plan the change"));
            assert_eq!(data.duration_ms, Some(840));
        }
        _ => unreachable!(),
    }
    let serialized = serde_json::to_string(&last.data).unwrap();
    assert!(!serialized.contains("secret raw reasoning"), "{serialized}");
}

#[test]
fn pi_streamed_thinking_summary_completes_when_the_final_snapshot_omits_it() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant","content":[],"timestamp":5_000}}),
        json!({"type":"message_update","message":{"role":"assistant","content":[
            {"type":"thinking","thinking":"secret raw reasoning","summary":"Plan the change","durationMs":840}
        ]}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[],"stopReason":"stop","timestamp":5_000}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let reasoning: Vec<_> = events
        .iter()
        .filter(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .collect();
    assert_eq!(
        reasoning.len(),
        2,
        "running then completed, never duplicated"
    );
    assert_eq!(reasoning[0].status, Some(p::ActivityStatus::Running));
    assert_eq!(reasoning[1].status, Some(p::ActivityStatus::Completed));
    assert_eq!(reasoning[0].key, reasoning[1].key);
    assert_eq!(reasoning[1].timestamp_ms, Some(5_000));
    match &reasoning[1].data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.display_summary.as_deref(), Some("Plan the change"));
            assert_eq!(data.duration_ms, Some(840));
        }
        _ => unreachable!(),
    }
}

#[test]
fn pi_completion_only_observation_is_still_visible_with_its_native_name() {
    let stream = [
        json!({"type":"tool_execution_end","toolCallId":"b1","toolName":"bash",
               "args":{"command":"echo hi"},
               "result":{"content":[{"type":"text","text":"hi"}]},
               "isError":false,"durationMs":15}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let command = events
        .iter()
        .find(|event| matches!(event.data, p::ActivityData::ToolCall(_)))
        .expect("a completion-only bash call is visible");
    assert!(matches!(
        &command.data,
        p::ActivityData::ToolCall(data)
            if data.status == p::ActivityStatus::Completed
                && data.input.as_ref().unwrap()["command"] == "echo hi"
                && data.output.as_deref() == Some("hi")
                && data.duration_ms == Some(15)
    ));
}

#[test]
fn pi_completed_tool_window_evicts_oldest_and_pins_active_tools() {
    const WINDOW: usize = 256;
    let mut records = vec![
        json!({"type":"tool_execution_start","toolCallId":"active","toolName":"bash",
            "args":{"command":"sleep"}}),
    ];
    for index in 0..=WINDOW {
        let id = format!("t{index}");
        records.push(json!({"type":"tool_execution_start","toolCallId":id,
            "toolName":"bash","args":{"command":"true"}}));
        records.push(json!({"type":"tool_execution_end","toolCallId":id,
            "toolName":"bash","args":{"command":"true"},
            "result":{"content":[{"type":"text","text":"ok"}]},"isError":false}));
    }
    // t0 is evicted after 257 completions. Late correlation-only completions must not reopen
    // it, and completion-only observations past a full window must not recreate a row.
    records.push(
        json!({"type":"tool_execution_end","toolCallId":"t0","toolName":"bash",
        "args":{"command":"late"},"result":{"content":[{"type":"text","text":"late"}]},
        "isError":false}),
    );
    records.push(json!({"type":"message_end","message":{"role":"toolResult",
        "toolCallId":"t0","content":[{"type":"text","text":"late result"}],"isError":false}}));
    records.push(
        json!({"type":"tool_execution_end","toolCallId":"orphan-at-cap",
        "toolName":"bash","args":{"command":"orphan"},
        "result":{"content":[{"type":"text","text":"late"}]},"isError":false}),
    );
    records.push(json!({"type":"turn_end","messages":[
        {"role":"toolResult","toolCallId":"snapshot-at-cap",
            "content":[{"type":"text","text":"late snapshot"}]}
    ]}));
    // New starts remain observable, and the active tool stays pinned across the full window.
    records.push(json!({"type":"tool_execution_start","toolCallId":"fresh",
        "toolName":"bash","args":{"command":"echo fresh"}}));
    records.push(json!({"type":"tool_execution_update","toolCallId":"active",
        "partialResult":{"content":[{"type":"text","text":"pinned progress"}]}}));
    records.push(json!({"type":"tool_execution_end","toolCallId":"active",
        "toolName":"bash","args":{"command":"sleep"},
        "result":{"content":[{"type":"text","text":"done"}]},"isError":false}));

    let (events, _) = parse(execution::HarnessKind::Pi, &stream(&records));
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
    assert_eq!(evicted[0].status, p::ActivityStatus::Running);
    assert_eq!(evicted[1].status, p::ActivityStatus::Completed);
    assert_eq!(evicted[1].output.as_deref(), Some("ok"));
    assert!(
        tools_for("orphan-at-cap").is_empty(),
        "a completion-only observation past the window must not create a row"
    );
    assert!(
        tools_for("snapshot-at-cap").is_empty(),
        "a snapshot tool result past the window must not create a row"
    );
    let fresh = tools_for("fresh");
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].status, p::ActivityStatus::Running);

    let active = tools_for("active");
    assert_eq!(
        active.len(),
        3,
        "the pinned active tool keeps start, progress and completion"
    );
    assert_eq!(active[1].progress.as_deref(), Some("pinned progress"));
    assert_eq!(active[2].status, p::ActivityStatus::Completed);
    assert_eq!(active[2].output.as_deref(), Some("done"));
}

#[test]
fn pi_protocol_records_supply_facts_but_never_become_activity() {
    let stream = [
        json!({"type": "response", "id": "p1", "command": "prompt", "success": true,
               "data": {"disposition": "started"}}),
        json!({"type": "queue_update", "steering": [], "followUp": ["more"]}),
        json!({"type": "extension_ui_request", "id": "u1", "method": "select"}),
        json!({"type": "response", "id": "p2", "command": "get_state", "success": true,
               "data": {"model": {"id": "group/deepseek"}, "sessionId": "session-42"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, facts) = parse(execution::HarnessKind::Pi, &stream);
    super::shared::assert_no_control_activity(&events);
    assert_eq!(
        facts.session_id.as_deref(),
        Some("session-42"),
        "a get_state reply supplies the session id"
    );
    assert_eq!(facts.model.as_deref(), Some("group/deepseek"));
    // Opening the session is a lifecycle item, not a fabricated tool/message.
    assert!(events
        .iter()
        .all(|event| matches!(event.data, p::ActivityData::Lifecycle(_))));
}

#[test]
fn pi_empty_and_whitespace_assistant_blocks_around_tools_emit_no_message_rows() {
    let stream = [
        json!({"type":"session","id":"s-empty"}),
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_start","contentIndex":0}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":""}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"toolcall_end","contentIndex":1,"toolCall":{"type":"toolCall","id":"t-empty","name":"bash","arguments":{"command":"echo hi"}}}}),
        json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[
                {"type":"text","text":""},
                {"type":"toolCall","id":"t-empty","name":"bash","arguments":{"command":"echo hi"}}
            ],
            "stopReason":"toolUse"
        }}),
        json!({"type":"tool_execution_start","toolCallId":"t-empty","toolName":"bash","args":{"command":"echo hi"}}),
        json!({"type":"tool_execution_end","toolCallId":"t-empty","toolName":"bash","args":{"command":"echo hi"},
               "result":{"content":[{"type":"text","text":"hi\n"}]},"isError":false,"durationMs":4}),
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"  \n\t"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"  \n\t"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"toolcall_end","contentIndex":1,"toolCall":{"type":"toolCall","id":"t-ws","name":"read","arguments":{"path":"notes.txt"}}}}),
        json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[
                {"type":"text","text":"  \n\t"},
                {"type":"toolCall","id":"t-ws","name":"read","arguments":{"path":"notes.txt"}}
            ],
            "stopReason":"toolUse"
        }}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);

    assert!(
        events
            .iter()
            .all(|event| !matches!(event.data, p::ActivityData::Message(_))),
        "empty or whitespace-only assistant blocks must not become Message rows: {events:?}"
    );
    for id in ["t-empty", "t-ws"] {
        assert!(
            events.iter().any(|event| {
                event.source_id.as_deref() == Some(id)
                    && matches!(event.data, p::ActivityData::ToolCall(_))
            }),
            "the real tool call {id} is preserved"
        );
    }
}

#[test]
fn pi_nonblank_delta_is_retained_and_completed_on_empty_text_end() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"partial "}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"text"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":""}}),
        json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[{"type":"text","text":"   "}],
            "stopReason":"stop"
        }}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let messages: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some((event.key.as_deref(), data)),
            _ => None,
        })
        .collect();

    assert!(
        !messages.is_empty(),
        "the observed nonblank delta is preserved"
    );
    assert!(messages.iter().all(|(_, data)| data.text.trim() != ""));
    assert_eq!(
        messages.last().unwrap().1.status,
        p::ActivityStatus::Completed,
        "an empty text_end and final snapshot must not leave the message running"
    );
    assert_eq!(messages.last().unwrap().1.text, "partial text");
    assert!(
        messages.iter().all(|(key, _)| *key == messages[0].0),
        "every observation of the block keeps one identity"
    );
}

#[test]
fn pi_empty_final_snapshot_without_text_end_completes_streamed_text() {
    for content in [json!([{"type":"text","text":""}]), json!([])] {
        let stream = [
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"draft response"}}),
            json!({"type":"message_end","message":{
                "role":"assistant",
                "content":content,
                "stopReason":"stop"
            }}),
        ]
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n");
        let (events, _) = parse(execution::HarnessKind::Pi, &stream);
        let messages: Vec<_> = events
            .iter()
            .filter_map(|event| match &event.data {
                p::ActivityData::Message(data) => Some(data),
                _ => None,
            })
            .collect();
        assert_eq!(
            messages.last().expect("message retained").text,
            "draft response"
        );
        assert_eq!(
            messages.last().unwrap().status,
            p::ActivityStatus::Completed,
            "the final snapshot closes the draft instead of leaving it incomplete"
        );
    }
}

#[test]
fn pi_final_snapshot_supersedes_conflicting_streamed_text() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"draft"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"block final"}}),
        json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[{"type":"text","text":"authoritative snapshot"}],
            "stopReason":"stop"
        }}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let messages: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some((event.key.as_deref(), data)),
            _ => None,
        })
        .collect();
    let (last_key, last) = messages.last().expect("final message projected");
    assert_eq!(last.text, "authoritative snapshot");
    assert_eq!(last.status, p::ActivityStatus::Completed);
    assert!(messages.iter().all(|(key, _)| key == last_key));
}

#[test]
fn pi_mixed_text_reasoning_and_tool_blocks_keep_display_safe_rows() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_start","contentIndex":0}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"secret raw reasoning"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_end","contentIndex":0,"content":"secret raw reasoning"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":"Visible answer"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"toolcall_end","contentIndex":2,"toolCall":{"type":"toolCall","id":"mixed-tool","name":"bash","arguments":{"command":"pwd"}}}}),
        json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[
                {"type":"thinking","thinking":"secret raw reasoning"},
                {"type":"text","text":"Visible answer"},
                {"type":"toolCall","id":"mixed-tool","name":"bash","arguments":{"command":"pwd"}}
            ],
            "stopReason":"toolUse"
        }}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);

    let messages: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(messages.last(), Some(&"Visible answer"));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::ToolCall(data) if data.name == "bash"
    )));
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.data, p::ActivityData::Reasoning(_))),
        "an empty reasoning block emits no Activity row"
    );
    for event in &events {
        let serialized = serde_json::to_string(&event.data).unwrap();
        assert!(!serialized.contains("secret raw reasoning"), "{serialized}");
    }
}

#[test]
fn pi_whitespace_only_interrupted_stream_projects_no_blank_running_row() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":" \n\t"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    assert!(events
        .iter()
        .all(|event| !matches!(event.data, p::ActivityData::Message(_))));
}

#[test]
fn pi_native_message_timestamps_map_to_activity_and_missing_times_stay_absent() {
    let (events, _) = parse(execution::HarnessKind::Pi, PI);

    let done = events
        .iter()
        .find(|event| {
            matches!(
                &event.data,
                p::ActivityData::Message(data) if data.text == "DONE" && data.status == p::ActivityStatus::Completed
            )
        })
        .expect("DONE message");
    assert_eq!(done.timestamp_ms, Some(1_796_635_334_264));

    let user = events
        .iter()
        .find(|event| {
            matches!(
                &event.data,
                p::ActivityData::Message(data) if data.text.starts_with("Now run")
            )
        })
        .expect("second user message");
    assert_eq!(user.timestamp_ms, Some(1_796_635_335_478));

    // The tool starts from the assistant message timestamp and keeps it through execution
    // records that carry no timestamp of their own.
    let tool_events: Vec<_> = events
        .iter()
        .filter(|event| matches!(
            &event.data,
            p::ActivityData::ToolCall(data) if data.input.as_ref().is_some_and(|input| input["command"] == "echo hi")
        ))
        .collect();
    assert!(!tool_events.is_empty());
    assert!(tool_events
        .iter()
        .all(|event| event.timestamp_ms == Some(1_796_635_331_324)));

    let stream = [
        json!({"type":"message_start","message":{"role":"assistant","content":[],"timestamp":5_000}}),
        json!({"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"thinking_start","contentIndex":0}}),
        json!({"type":"message_update","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","contentIndex":1,"delta":"streamed"}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","summary":"Timed summary"},{"type":"text","text":"streamed"}],"timestamp":5_000}}),
        json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"untimed"}]}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let timed_reasoning = events
        .iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("timed reasoning");
    assert_eq!(timed_reasoning.timestamp_ms, Some(5_000));
    assert!(matches!(
        &timed_reasoning.data,
        p::ActivityData::Reasoning(data)
            if data.display_summary.as_deref() == Some("Timed summary")
    ));
    let timed_message = events
        .iter()
        .find(|event| {
            matches!(
                &event.data,
                p::ActivityData::Message(data) if data.text == "streamed"
            )
        })
        .expect("timed message");
    assert_eq!(timed_message.timestamp_ms, Some(5_000));
    let untimed = events
        .iter()
        .find(|event| {
            matches!(
                &event.data,
                p::ActivityData::Message(data) if data.text == "untimed"
            )
        })
        .expect("untimed message");
    assert_eq!(untimed.timestamp_ms, None);
}

#[test]
fn pi_lifecycle_boundaries_carry_native_event_timestamps() {
    let stream = [
        json!({"type":"agent_start","timestamp":1_000}),
        json!({"type":"turn_start"}),
        json!({"type":"message_start","message":{"role":"assistant","content":[],"timestamp":2_000}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"oops"}],"stopReason":"error","timestamp":2_000}}),
        json!({"type":"turn_end","message":{"role":"assistant","content":[],"stopReason":"error","timestamp":2_500}}),
        json!({"type":"agent_end","messages":[
            {"role":"assistant","content":[],"timestamp":3_000},
            {"role":"assistant","content":[],"timestamp":3_500}
        ]}),
        json!({"type":"agent_settled","aborted":false,"timestampMs":4_000}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let lifecycle = |scope, phase| {
        events
            .iter()
            .find(|event| {
                matches!(
                    &event.data,
                    p::ActivityData::Lifecycle(data)
                        if data.scope == scope && data.phase == phase
                )
            })
            .expect("lifecycle event")
            .timestamp_ms
    };
    assert_eq!(
        lifecycle(p::LifecycleScope::Agent, p::LifecyclePhase::Start),
        Some(1_000),
        "top-level native timestamp is preserved"
    );
    assert_eq!(
        lifecycle(p::LifecycleScope::Turn, p::LifecyclePhase::End),
        Some(2_500),
        "turn_end uses its nested message timestamp"
    );
    assert_eq!(
        lifecycle(p::LifecycleScope::Agent, p::LifecyclePhase::End),
        Some(3_500),
        "agent_end uses the last timestamped native message snapshot"
    );
    assert_eq!(
        lifecycle(p::LifecycleScope::Agent, p::LifecyclePhase::Settled),
        Some(4_000),
        "top-level timestampMs on agent_settled is preserved"
    );

    let untimed = [
        json!({"type":"agent_start"}),
        json!({"type":"agent_end","messages":[]}),
        json!({"type":"agent_settled","aborted":false}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &untimed);
    assert!(events.iter().all(|event| event.timestamp_ms.is_none()));
}

#[test]
fn pi_completion_only_without_duration_does_not_fabricate_zero() {
    let stream = [
        json!({"type":"tool_execution_end","toolCallId":"b1","toolName":"bash",
               "args":{"command":"echo hi"},
               "result":{"content":[{"type":"text","text":"hi"}]},
               "isError":false}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let data = events
        .iter()
        .find_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) => Some(data),
            _ => None,
        })
        .expect("completion-only tool");
    assert_eq!(data.duration_ms, None);
}

#[test]
fn pi_oversized_content_index_is_skipped_and_later_records_still_process() {
    let stream = [
        json!({"type":"session","id":"s-bounds"}),
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_start","message":{"role":"assistant"}}),
        // The minimal malformed record from the audit: an oversized text block index must not
        // grow the block vector or abort the message.
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_start","contentIndex":1_000_000_000u64}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":u64::MAX,"delta":"discarded delta"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":9_999_999_999u64,"content":"discarded end"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_start","contentIndex":1_000_000_000u64}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":1_000_000_000u64,"delta":"discarded thinking"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_end","contentIndex":1_000_000_000u64,"content":"discarded thinking"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"toolcall_end","contentIndex":1_000_000_000u64,"toolCall":{"type":"toolCall","id":"bad-tool","name":"bash","arguments":{"command":"echo bad"}}}}),
        json!({"type":"message_update","message":{"role":"assistant","contentIndex":1_000_000_000u64,"delta":"discarded message delta"}}),
        json!({"type":"message_update","contentIndex":1_000_000_000u64,"delta":"discarded top-level delta"}),
        // Valid records after the malformed ones still project and complete normally.
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_start","contentIndex":0}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Still "}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"processed"}}),
        json!({"type":"message_update","message":{"role":"assistant","contentIndex":0,"delta":" appended"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"Still processed appended"}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Still processed appended"}],"stopReason":"stop"}}),
        json!({"type":"agent_settled","aborted":false}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, facts) = parse(execution::HarnessKind::Pi, &stream);

    assert!(
        events.iter().all(|event| !matches!(
            &event.data,
            p::ActivityData::Message(data) if data.text.contains("discarded")
        )),
        "oversized indices must not project message text"
    );
    assert!(events
        .iter()
        .all(|event| !matches!(event.data, p::ActivityData::Reasoning(_))));
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.data, p::ActivityData::ToolCall(_))),
        "an oversized tool-call block index is skipped, not projected"
    );
    let completed = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.status == p::ActivityStatus::Completed => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!completed.is_empty());
    assert!(
        completed
            .iter()
            .all(|text| *text == "Still processed appended"),
        "{completed:?}"
    );
    assert!(events.iter().any(|event| matches!(
        event.data,
        p::ActivityData::Lifecycle(ref data)
            if data.scope == p::LifecycleScope::Agent && data.phase == p::LifecyclePhase::Settled
    )));
    assert_eq!(facts.end_outcome, Some(p::RunEndOutcome::Completed));
}

#[test]
fn pi_content_index_cutoff_accepts_1023_and_rejects_1024() {
    let mut content = vec![serde_json::Value::Null; 1025];
    content[1023] = json!({"type":"text","text":"kept snapshot"});
    content[1024] = json!({"type":"text","text":"discarded snapshot"});
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":1023,"delta":"kept delta"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":1024,"delta":"discarded delta"}}),
        json!({"type":"message_end","message":{"role":"assistant","content":content,"stopReason":"stop"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);
    let messages: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(messages, ["kept delta", "kept snapshot"]);
}

#[test]
fn pi_malformed_content_index_values_are_skipped_and_later_records_still_process() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":-1,"delta":"negative index"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_start","contentIndex":"0"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":null,"content":"null index"}}),
        json!({"type":"message_update","message":{"role":"assistant","contentIndex":-1,"delta":"negative message delta"}}),
        json!({"type":"message_update","contentIndex":"0","delta":"string top-level delta"}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"valid"}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"valid"}],"stopReason":"stop"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);

    let messages = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect::<Vec<_>>();
    assert!(!messages.is_empty());
    assert!(messages.iter().all(|text| *text == "valid"), "{messages:?}");
}

#[test]
fn pi_message_delta_content_indexes_select_their_valid_block() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","message":{"role":"assistant","contentIndex":0,"delta":"first"}}),
        json!({"type":"message_update","message":{"role":"assistant","contentIndex":1,"delta":"second"}}),
        json!({"type":"message_update","contentIndex":0,"delta":"+"}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"first+"},{"type":"text","text":"second"}],"stopReason":"stop"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Pi, &stream);

    let completed = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.status == p::ActivityStatus::Completed => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    assert_eq!(completed, vec!["first+", "second"]);
}
