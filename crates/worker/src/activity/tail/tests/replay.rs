use super::*;

#[test]
fn a_corrupt_checkpoint_is_rejected_and_a_missing_one_starts_empty() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("activity.json");
    assert_eq!(
        load_activity_checkpoint(&path).unwrap(),
        ActivityCheckpoint::fresh()
    );
    std::fs::write(&path, b"{not-json").unwrap();
    let error = load_activity_checkpoint(&path).unwrap_err();
    assert!(error.contains("corrupt Activity checkpoint"), "{error}");
    std::fs::write(
        &path,
        br#"{"offset":10,"nextSeq":5,"pending":[],"facts":{},"unexpected":true}"#,
    )
    .unwrap();
    let error = load_activity_checkpoint(&path).unwrap_err();
    assert!(error.contains("corrupt Activity checkpoint"), "{error}");
}

#[test]
fn a_checkpoint_keeps_the_open_keys_and_next_seq() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null}),
    );
    let batch = tailer.poll(&events);
    assert_eq!(batch.next_seq, 1);
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.next_seq, 1);
    assert_eq!(checkpoint.pending.len(), 1);
    assert_eq!(checkpoint.pending[0].key, "tool:t1");
    assert_eq!(checkpoint.pending[0].item.seq, 0);
}

#[test]
fn pi_restart_does_not_duplicate_items() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(&events, &json!({"type": "session", "id": "s"}));
    append(
        &events,
        &json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "one"}],
            "model": "m"
        }}),
    );
    let first = drain(&mut tailer, &events);
    assert!(first
        .items
        .iter()
        .any(|item| matches!(item.data, protocol::ActivityData::Message(_))));
    // Restart with the accepted prefix, then observe a second turn.
    let mut resumed = ActivityTailer::new(HarnessKind::Pi, tailer.checkpoint());
    append(
        &events,
        &json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "two"}],
            "model": "m"
        }}),
    );
    let next = drain(&mut resumed, &events);
    assert_eq!(next.items.len(), 1, "only the new message is uploaded");
    assert!(matches!(
        &next.items[0].data,
        ActivityData::Message(data) if data.text == "two"
    ));
}

#[test]
fn claude_restart_does_not_duplicate_items() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    append(
        &events,
        &json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
    );
    append(
        &events,
        &json!({"type":"result","subtype":"success","is_error":false,"result":"one","session_id":"s",
                "usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":4,"cache_creation_input_tokens":1}}),
    );
    let first = drain(&mut tailer, &events);
    assert!(
        first
            .items
            .iter()
            .all(|item| !matches!(item.data, ActivityData::Message(_))),
        "a result record is not an Activity message"
    );
    assert!(
        first
            .items
            .iter()
            .any(|item| matches!(item.data, ActivityData::Lifecycle(_))),
        "the init still opens its Session and Turn lifecycle items"
    );

    let mut resumed = ActivityTailer::new(HarnessKind::Claude, tailer.checkpoint());
    // A second turn's result adds no Activity message; the trailing text is not uploaded.
    append(
        &events,
        &json!({"type":"result","subtype":"success","is_error":false,"result":"two","session_id":"s",
                "usage":{"input_tokens":7,"output_tokens":3,"cache_read_input_tokens":2,"cache_creation_input_tokens":0}}),
    );
    let next = drain(&mut resumed, &events);
    assert!(next.items.is_empty());
    let finished = resumed.finish(&events);
    assert!(
        finished
            .items
            .iter()
            .all(|item| !matches!(item.data, protocol::ActivityData::Message(_))),
        "result records are not message items"
    );
}

#[test]
fn restart_before_the_accepted_prefix_does_not_drop_a_later_completion() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"long"}}
        ]},"parent_tool_use_id":null}),
    );
    let start = tailer.poll(&events);
    let seq = start.items[0].seq;

    let mut resumed = ActivityTailer::new(HarnessKind::Claude, tailer.checkpoint());
    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    let done = resumed.poll(&events);
    assert_eq!(done.items.len(), 1);
    assert_eq!(
        done.items[0].seq, seq,
        "the completion reuses the accepted seq"
    );
    assert_eq!(status(&done.items[0]), Some(ActivityStatus::Completed));
}

#[test]
fn a_final_turn_failure_survives_restart_replay() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Codex);
    append(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
    );
    append(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":"failed","items":[],"error":{"message":"exhausted"}}}}),
    );
    let ended = tailer.finish(&events);
    assert!(ended.ended);
    assert_eq!(
        tailer.facts().end_outcome,
        Some(protocol::RunEndOutcome::Failed)
    );

    // A restarted Worker replays the accepted prefix and derives the same observation.
    let resumed = ActivityTailer::new(HarnessKind::Codex, tailer.checkpoint());
    assert_eq!(
        resumed.facts().end_outcome,
        Some(protocol::RunEndOutcome::Failed),
        "the outcome is reconstructed from durable evidence, not guessed"
    );
}

#[test]
fn an_inconclusive_ending_after_restart_reports_no_outcome() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Codex);
    append(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
    );
    append(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"tu","status":"inProgress","items":[]}}}),
    );
    tailer.poll(&events);
    assert!(tailer.checkpoint().offset > 0);
    let mut resumed = ActivityTailer::new(HarnessKind::Codex, tailer.checkpoint());
    // The process is gone: the open turn never completed, so there is no conclusive ending.
    resumed.finish(&events);
    assert_eq!(resumed.facts().end_outcome, None);
}

#[test]
fn acp_checkpoint_restore_suppresses_session_load_replay() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Acp);
    for record in [
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
            "agentCapabilities":{"loadSession":true}}}),
        json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one"}}}}),
        json!({"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}),
    ] {
        append(&events, &record);
    }
    let first = tailer.poll(&events);
    assert!(first
        .items
        .iter()
        .any(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "one")));
    assert_eq!(
        tailer.facts().end_outcome,
        Some(protocol::RunEndOutcome::Completed)
    );
    let checkpoint = persist_checkpoint(&tailer.checkpoint());
    assert!(checkpoint.parser_state.is_some());

    let mut restored = ActivityTailer::new(HarnessKind::Acp, checkpoint);
    for record in [
        // Replayed history before the empty session/load response.
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one"}}}}),
        json!({"jsonrpc":"2.0","id":7,"result":{}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"two"}}}}),
        json!({"jsonrpc":"2.0","id":8,"result":{"stopReason":"end_turn"}}),
    ] {
        append(&events, &record);
    }
    let second = restored.poll(&events);
    let messages: Vec<_> = second
        .items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        messages,
        ["two"],
        "replayed history is excluded after restore"
    );
    assert_eq!(
        restored.facts().end_outcome,
        Some(protocol::RunEndOutcome::Completed)
    );
}
