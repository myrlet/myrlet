use super::*;

fn fixture_events(raw: &str) -> Vec<Native> {
    let mut codec = opened(false);
    // The fixture streams carry the prompt response as JSON-RPC id 5.
    codec.next_id = 4;
    let (_, staged) = codec.encode(1, &Command::Prompt("go".into())).unwrap();
    assert!(!staged);
    let mut events = Vec::new();
    for line in raw.lines().filter(|line| !line.trim().is_empty()) {
        let record: Value = serde_json::from_str(line).unwrap();
        let decoded = codec.decode(&record);
        assert!(decoded.replies.is_empty());
        assert!(decoded.followups.is_empty());
        events.extend(decoded.events);
    }
    events
}

fn round_note(events: &[Native]) -> (Option<String>, Option<protocol::Usage>) {
    events
        .iter()
        .rev()
        .find_map(|event| match event {
            Native::Note { text, usage } if text.is_some() || usage.is_some() => {
                Some((text.clone(), *usage))
            }
            _ => None,
        })
        .expect("Round Result/Usage note")
}

#[test]
fn opencode_fixture_maps_result_usage_and_final_message() {
    let events = fixture_events(include_str!(
        "../../../../../tests/fixtures/acp/opencode.jsonl"
    ));
    let (text, usage) = round_note(&events);
    assert_eq!(text.as_deref(), Some("Listed files."));
    assert_eq!(
        usage,
        Some(protocol::Usage {
            input_tokens: Some(120),
            output_tokens: Some(30),
            cache_read_tokens: Some(40),
            cache_write_tokens: Some(5),
            reasoning_tokens: Some(7),
        })
    );
    assert!(events.contains(&Native::Settled { interrupted: false }));
}

#[test]
fn claude_fixture_keeps_final_message_and_reported_zero_usage() {
    let events = fixture_events(include_str!(
        "../../../../../tests/fixtures/acp/claude.jsonl"
    ));
    let (text, usage) = round_note(&events);
    assert_eq!(text.as_deref(), Some("The config is safe."));
    assert_eq!(
        usage,
        Some(protocol::Usage {
            input_tokens: Some(50),
            output_tokens: Some(10),
            cache_read_tokens: Some(20),
            cache_write_tokens: Some(0),
            reasoning_tokens: None,
        })
    );
}

#[test]
fn goose_fixture_ignores_context_usage_update_and_absent_counters() {
    let events = fixture_events(include_str!(
        "../../../../../tests/fixtures/acp/goose.jsonl"
    ));
    let (text, usage) = round_note(&events);
    assert_eq!(text.as_deref(), Some("Done."));
    assert_eq!(
        usage,
        Some(protocol::Usage {
            input_tokens: Some(70),
            output_tokens: Some(12),
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        })
    );
}

#[test]
fn codex_fixture_excludes_leading_warnings_and_progress_from_round_result() {
    let events = fixture_events(include_str!(
        "../../../../../tests/fixtures/acp/codex.jsonl"
    ));
    let (text, usage) = round_note(&events);
    assert_eq!(text.as_deref(), Some("Final answer."));
    assert_eq!(
        usage,
        Some(protocol::Usage {
            input_tokens: Some(100),
            output_tokens: Some(20),
            cache_read_tokens: Some(0),
            cache_write_tokens: None,
            reasoning_tokens: Some(5),
        })
    );
}

#[test]
fn dsh_kimi_fixture_uses_last_attributed_block_without_message_ids() {
    let events = fixture_events(include_str!(
        "../../../../../tests/fixtures/acp/dsh_kimi.jsonl"
    ));
    let (text, usage) = round_note(&events);
    assert_eq!(text.as_deref(), Some("Kimi result."));
    assert_eq!(
        usage,
        Some(protocol::Usage {
            input_tokens: Some(9),
            output_tokens: None,
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        })
    );
}

#[test]
fn replayed_prompt_completion_fences_late_live_updates() {
    let mut codec = opened(false);
    codec.replay_active_decoded(&json!({"id":7,"result":{"stopReason":"end_turn"}}));
    assert!(!codec.prompt_in_flight);
    assert!(codec
        .decode(
            &json!({"method":"session/update","params":{"sessionId":"s1",
        "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"late"}}}})
        )
        .events
        .is_empty());
}

#[test]
fn unattributed_blocks_do_not_span_attributed_chunks_of_the_same_message() {
    let mut codec = opened(false);
    codec.text.append_message("warning", None);
    codec.text.append_message("working", Some("a"));
    codec.text.append_message("unrelated", None);
    codec.text.append_message("...", Some("a"));
    codec.text.append_message("final ", None);
    codec.text.append_message("answer", None);
    assert_eq!(
        codec.text.final_message_text().as_deref(),
        Some("final answer")
    );
}

#[test]
fn distinct_attributed_messages_separate_unattributed_output() {
    let mut codec = opened(false);
    let _ = codec.encode(1, &Command::Prompt("go".into()));
    for (id, text) in [
        (Some("a"), "Working"),
        (None, "Warning"),
        (Some("b"), "Done"),
        (None, "Answer"),
    ] {
        let mut update = json!({"sessionUpdate":"agent_message_chunk",
            "content":{"type":"text","text":text}});
        if let Some(id) = id {
            update["messageId"] = json!(id);
        }
        decode(
            &mut codec,
            json!({"method":"session/update","params":{"sessionId":"s1","update":update}}),
        );
    }
    let events = decode(
        &mut codec,
        json!({"id":1,"result":{"stopReason":"end_turn"}}),
    )
    .events;
    assert_eq!(round_note(&events).0.as_deref(), Some("Answer"));
}

#[test]
fn a_later_unattributed_block_wins_after_an_attributed_block_and_tool_boundary() {
    let mut codec = opened(false);
    let _ = codec.encode(1, &Command::Prompt("go".into()));
    let mut events = Vec::new();
    for record in [
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","messageId":"msg-progress",
                "content":{"type":"text","text":"Inspecting the file."}}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Read",
                "kind":"read","status":"completed"}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk",
                "content":{"type":"text","text":"Unattributed final answer."}}}}),
        json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
    ] {
        events.extend(decode(&mut codec, record).events);
    }
    let (text, _) = round_note(&events);
    assert_eq!(text.as_deref(), Some("Unattributed final answer."));
}

#[test]
fn a_leading_unattributed_warning_is_excluded_by_a_later_attributed_final() {
    let mut codec = opened(false);
    let _ = codec.encode(1, &Command::Prompt("go".into()));
    let mut events = Vec::new();
    for record in [
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk",
                "content":{"type":"text","text":"Warning: leading notice\n"}}}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","messageId":"msg-final",
                "content":{"type":"text","text":"Final answer."}}}}),
        json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn"}}),
    ] {
        events.extend(decode(&mut codec, record).events);
    }
    let (text, _) = round_note(&events);
    assert_eq!(text.as_deref(), Some("Final answer."));
}

#[test]
fn usage_only_result_and_absent_usage_are_distinguished() {
    let mut codec = opened(false);
    let _ = codec.encode(1, &Command::Prompt("go".into()));
    let usage_only = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":1,"result":{"stopReason":"end_turn",
            "usage":{"outputTokens":3}}}),
    );
    assert_eq!(
        usage_only.events,
        vec![
            Native::Response {
                op: 1,
                result: Ok(NativeReply::default())
            },
            Native::Note {
                text: None,
                usage: Some(protocol::Usage {
                    output_tokens: Some(3),
                    ..protocol::Usage::default()
                }),
            },
            Native::Settled { interrupted: false },
        ]
    );
    let _ = codec.encode(2, &Command::Prompt("go".into()));
    let absent = decode(
        &mut codec,
        json!({"jsonrpc":"2.0","id":2,"result":{"stopReason":"end_turn"}}),
    );
    assert!(absent
        .events
        .iter()
        .all(|event| !matches!(event, Native::Note { .. })));
}
