use super::*;

#[test]
fn pi_late_progress_never_downgrades_a_successful_or_failed_tool() {
    for is_error in [false, true] {
        let (_temp, events) = event_path();
        let mut tailer = fresh_tailer(HarnessKind::Pi);
        append(
            &events,
            &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
        );
        append(
            &events,
            &json!({"type":"tool_execution_update","toolCallId":"t1",
                "partialResult":{"content":[{"type":"text","text":"waiting"}]}}),
        );
        let running = tailer.poll(&events);
        let seq = tool_item(&running.items).seq;

        append_tool_completion(&events, HarnessKind::Pi, is_error, "terminal output");
        let completed = tailer.poll(&events);
        let item = completed
            .items
            .iter()
            .find(|item| item.seq == seq)
            .expect("completion updates the same row");
        assert!(matches!(
            &item.data,
            ActivityData::ToolCall(data)
                if data.status == ActivityStatus::Completed
                    && data.is_error == Some(is_error)
                    && data.output.as_deref() == Some("terminal output")
                    && data.progress.as_deref() == Some("waiting")
        ));

        // Delayed progress, a duplicate start and a duplicate end all arrive after the
        // terminal result and must neither reopen nor overwrite it.
        append(
            &events,
            &json!({"type":"tool_execution_update","toolCallId":"t1",
                "partialResult":{"content":[{"type":"text","text":"late progress"}]}}),
        );
        append(
            &events,
            &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"other"}}),
        );
        append_tool_completion(&events, HarnessKind::Pi, !is_error, "duplicate terminal");
        append(
            &events,
            &json!({"type":"tool_execution_update","toolCallId":"t1"}),
        );
        let ignored = tailer.poll(&events);
        assert!(
            ignored.items.is_empty(),
            "late tool observations after terminal are ignored: {:?}",
            ignored.items
        );
        let end = tailer.finish(&events);
        assert!(end.ended);
        assert!(
            end.items.is_empty(),
            "the terminal result is never rewritten as incomplete"
        );
    }
}

#[test]
fn pi_duplicate_tool_events_keep_one_terminal_row_and_sequence() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"t1",
            "partialResult":{"content":[{"type":"text","text":"first progress"}]}}),
    );
    append_tool_completion(&events, HarnessKind::Pi, false, "first result");
    append_tool_completion(&events, HarnessKind::Pi, true, "duplicate result");
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"t1",
            "partialResult":{"content":[{"type":"text","text":"late progress"}]}}),
    );
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 1, "duplicate events keep one row");
    let item = tool_item(&batch.items);
    assert_eq!(item.seq, 0);
    assert!(matches!(
        &item.data,
        ActivityData::ToolCall(data)
            if data.status == ActivityStatus::Completed
                && data.is_error == Some(false)
                && data.output.as_deref() == Some("first result")
                && data.progress.as_deref() == Some("first progress")
    ));

    // A later transcript snapshot repeating the completed tool result is also ignored.
    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"user",
            "content":[{"type":"toolResult","toolCallId":"t1",
                "content":[{"type":"text","text":"snapshot duplicate"}],"isError":true}]
        }]}),
    );
    let snapshot = tailer.poll(&events);
    assert!(
        snapshot.items.iter().all(|item| item.seq != 0),
        "the snapshot does not rewrite the completed tool: {:?}",
        snapshot.items
    );
    let end = tailer.finish(&events);
    assert!(end.ended);
    assert!(end.items.is_empty());
}

#[test]
fn pi_restart_keeps_terminal_correlation_tombstone_for_duplicate_start() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"echo first"}}),
    );
    append_tool_completion(&events, HarnessKind::Pi, false, "first result");
    let first = tailer.poll(&events);
    assert_eq!(first.items.len(), 1);
    let seq = first.items[0].seq;
    assert_eq!(status(&first.items[0]), Some(ActivityStatus::Completed));
    let checkpoint = tailer.checkpoint();
    assert_eq!(
        checkpoint.terminal,
        vec![TerminalCorrelation {
            key: "pi-tool:t1".into(),
            seq,
        }]
    );

    let restored = persist_checkpoint(&checkpoint);

    // Restart from the persisted JSON checkpoint and observe a duplicate start plus late
    // progress for the terminal tool.
    let mut resumed = ActivityTailer::new(HarnessKind::Pi, restored);
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"duplicate"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"t1",
            "partialResult":{"content":[{"type":"text","text":"late"}]}}),
    );
    let duplicate = resumed.poll(&events);
    assert!(
        duplicate.items.is_empty(),
        "duplicate start/progress after restart must be ignored: {:?}",
        duplicate.items
    );
    assert_eq!(duplicate.next_seq, checkpoint.next_seq);
    assert!(resumed.finish(&events).items.is_empty());
}

#[test]
fn pi_restart_keeps_terminal_correlation_tombstone_for_snapshot_result() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"echo first"}}),
    );
    append_tool_completion(&events, HarnessKind::Pi, false, "first result");
    let first = tailer.poll(&events);
    assert_eq!(first.items.len(), 1);
    let seq = first.items[0].seq;
    let checkpoint = tailer.checkpoint();
    let restored = persist_checkpoint(&checkpoint);

    let mut resumed = ActivityTailer::new(HarnessKind::Pi, restored);
    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"user",
            "content":[{"type":"toolResult","toolCallId":"t1",
                "content":[{"type":"text","text":"snapshot duplicate"}],"isError":true}]
        }]}),
    );
    let snapshot = resumed.poll(&events);
    assert!(
        snapshot
            .items
            .iter()
            .all(|item| !matches!(item.data, ActivityData::ToolCall(_))),
        "snapshot must not create a second terminal tool row: {:?}",
        snapshot.items
    );
    let after = resumed.checkpoint();
    assert_eq!(after.terminal.len(), 1);
    assert_eq!(after.terminal[0].key, "pi-tool:t1");
    assert_eq!(after.terminal[0].seq, seq);
    assert!(resumed.finish(&events).items.is_empty());
}

#[test]
fn pi_bounded_progress_is_preserved_in_the_checkpoint_and_restored_incomplete_item() {
    let (_temp, events) = event_path();
    let long_progress = "x".repeat(2048);
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"t1",
            "partialResult":{"content":[{"type":"text","text":long_progress}]}}),
    );
    let running = tailer.poll(&events);
    let progress = match &tool_item(&running.items).data {
        ActivityData::ToolCall(data) => data.progress.clone().expect("bounded progress"),
        _ => unreachable!(),
    };
    assert!(
        progress.len() <= 1024,
        "progress stays bounded: {}",
        progress.len()
    );
    assert!(progress.contains("truncated"));

    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.pending.len(), 1);
    assert!(matches!(
        &checkpoint.pending[0].item.data,
        ActivityData::ToolCall(data) if data.progress.as_deref() == Some(progress.as_str())
    ));
    let serialized = serde_json::to_string(&checkpoint).unwrap();
    assert!(
        !serialized.contains(&long_progress),
        "the checkpoint stores the bounded projection, not the raw oversized progress"
    );

    let mut restored = ActivityTailer::new(HarnessKind::Pi, checkpoint);
    let end = restored.finish(&events);
    let item = tool_item(&end.items);
    assert_eq!(status(item), Some(ActivityStatus::Incomplete));
    assert!(matches!(
        &item.data,
        ActivityData::ToolCall(data) if data.progress.as_deref() == Some(progress.as_str())
    ));
}
