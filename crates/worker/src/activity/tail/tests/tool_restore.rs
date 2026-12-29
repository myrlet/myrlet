use super::*;

fn append_tool_start(events: &Path, kind: HarnessKind) {
    match kind {
        HarnessKind::Claude => append(
            events,
            &json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 5"}}
            ]},"parent_tool_use_id":null}),
        ),
        HarnessKind::Pi => append(
            events,
            &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
        ),
        HarnessKind::Codex => {
            append(
                events,
                &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
            );
            append(
                events,
                &json!({"method":"turn/started","params":{"threadId":"th",
                    "turn":{"id":"tu","status":"inProgress","items":[]}}}),
            );
            append(
                events,
                &json!({"method":"item/started","params":{"threadId":"th","turnId":"tu",
                    "item":{"id":"t1","type":"commandExecution","command":"sleep 5","status":"inProgress"}}}),
            );
        }
        HarnessKind::Acp => append(
            events,
            &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Bash",
                    "kind":"execute","status":"in_progress","rawInput":{"command":"sleep 5"}}}}),
        ),
    }
}

fn append_tool_progress(events: &Path, kind: HarnessKind) {
    match kind {
        HarnessKind::Claude => append(
            events,
            &json!({"type":"tool_progress","tool_use_id":"t1","tool_name":"Bash","elapsed_time_seconds":3}),
        ),
        HarnessKind::Pi => append(
            events,
            &json!({"type":"tool_execution_update","toolCallId":"t1",
                "partialResult":{"content":[{"type":"text","text":"waiting"}]}}),
        ),
        HarnessKind::Codex => {}
        HarnessKind::Acp => append(
            events,
            &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                    "status":"in_progress","content":[{"type":"content",
                        "content":{"type":"text","text":"waiting"}}]}}}),
        ),
    }
}

fn expected_tool(kind: HarnessKind) -> (&'static str, serde_json::Value, Option<&'static str>) {
    match kind {
        HarnessKind::Claude => ("Bash", json!({"command":"sleep 5"}), Some("elapsed 3s")),
        HarnessKind::Pi => ("bash", json!({"command":"sleep 5"}), Some("waiting")),
        HarnessKind::Codex => ("commandExecution", json!({"command":"sleep 5"}), None),
        HarnessKind::Acp => ("Bash", json!({"command":"sleep 5"}), None),
    }
}

#[test]
fn restored_tool_start_finalizes_incomplete_with_prior_payload_for_every_adapter() {
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
        let (_temp, events) = event_path();
        let boundaries = Arc::new(RoundBoundaryStore::new());
        boundaries.begin(task.clone(), 1, 0);
        append_tool_start(&events, kind);
        append_tool_progress(&events, kind);
        let end_offset = std::fs::metadata(&events).unwrap().len();
        boundaries.settle(&task, 1, end_offset);
        boundaries.begin(task.clone(), 2, end_offset);

        let mut tailer = fresh_tailer(kind)
            .with_task_id(task.clone())
            .with_boundaries(boundaries);
        let first = tailer.poll(&events);
        let opened = tool_item(&first.items);
        let seq = opened.seq;
        assert_eq!(opened.round_number, Some(1));
        let checkpoint = tailer.checkpoint();
        assert_eq!(checkpoint.pending.len(), 1);
        assert_eq!(checkpoint.pending[0].item.seq, seq);
        let normal_end = tailer.finish(&events);

        let mut restored_checkpoint = checkpoint.clone();
        // Recovery rebuilds boundary collectors from durable lifecycle data; the pending item
        // must keep its own payload, seq and original Round attribution in the checkpoint.
        restored_checkpoint.rounds.clear();
        let mut restored =
            ActivityTailer::new(kind, restored_checkpoint.clone()).with_task_id(task.clone());
        assert!(
            restored.poll(&events).items.is_empty(),
            "{kind:?}: the accepted prefix is not replayed"
        );
        let restored_end = restored.finish(&events);

        assert!(restored_end.ended);
        assert_eq!(
            normal_end.items, restored_end.items,
            "{kind:?}: normal finish and restored finish produce the same item"
        );
        let item = tool_item(&restored_end.items);
        assert_eq!(item.seq, seq, "{kind:?}: the original seq is kept");
        assert_eq!(
            item.round_number,
            Some(1),
            "{kind:?}: the original Round attribution is kept"
        );
        assert_eq!(status(item), Some(ActivityStatus::Incomplete));
        let (name, input, progress) = expected_tool(kind);
        assert!(matches!(
            &item.data,
            ActivityData::ToolCall(data)
                if data.name == name
                    && data.input.as_ref() == Some(&input)
                    && data.progress.as_deref() == progress
        ));
        assert_eq!(restored_end.offset, checkpoint.offset);
        assert_eq!(restored_end.next_seq, checkpoint.next_seq);
        assert!(restored.checkpoint().pending.is_empty());
    }
}

#[test]
fn completion_after_restore_keeps_prior_payload_and_finishes_without_stale_running_row() {
    for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
        let (_temp, events) = event_path();
        append_tool_start(&events, kind);
        append_tool_progress(&events, kind);

        let mut first = fresh_tailer(kind);
        let opened = first.poll(&events);
        let seq = tool_item(&opened.items).seq;
        let checkpoint = first.checkpoint();
        assert_eq!(checkpoint.pending.len(), 1);

        let mut restored = ActivityTailer::new(kind, checkpoint.clone());
        assert!(restored.poll(&events).items.is_empty());

        append_tool_completion(&events, kind, false, "done");
        let completed = restored.poll(&events);
        assert_eq!(
            completed.items.len(),
            1,
            "{kind:?}: only the completion after the accepted prefix is uploaded"
        );
        let item = tool_item(&completed.items);
        assert_eq!(item.seq, seq, "{kind:?}: completion reuses the start seq");
        assert_eq!(status(item), Some(ActivityStatus::Completed));
        let (name, input, progress) = expected_tool(kind);
        assert!(matches!(
            &item.data,
            ActivityData::ToolCall(data)
                if data.name == name
                    && data.input.as_ref() == Some(&input)
                    && data.progress.as_deref() == progress
                    && data.output.as_deref().is_some_and(|text| text.contains("done"))
                    && data.is_error == Some(false)
        ));

        let end = restored.finish(&events);
        assert!(end.ended);
        assert!(
            end.items.is_empty(),
            "{kind:?}: a completed tool is not re-emitted as incomplete"
        );
        assert!(restored.checkpoint().pending.is_empty());
    }
}

#[test]
fn restored_tool_completions_preserve_category_name_and_start_timestamp() {
    for kind in [HarnessKind::Claude, HarnessKind::Pi, HarnessKind::Acp] {
        let (_temp, events) = event_path();
        match kind {
            HarnessKind::Claude => {
                append(
                    &events,
                    &json!({
                        "type":"assistant",
                        "timestamp":"2026-12-17T10:00:01.000Z",
                        "message":{"content":[{"type":"tool_use","id":"t1","name":"Bash",
                            "input":{"command":"sleep 5"}}]}
                    }),
                );
            }
            HarnessKind::Pi => {
                append(
                    &events,
                    &json!({"type":"tool_execution_start","timestampMs":1000,
                        "toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
                );
            }
            HarnessKind::Acp => {
                append(
                    &events,
                    &json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}),
                );
                append(
                    &events,
                    &json!({"jsonrpc":"2.0","timestampMs":1000,
                        "method":"session/update","params":{"sessionId":"s1",
                            "update":{"sessionUpdate":"tool_call","toolCallId":"t1",
                                "title":"Bash","kind":"execute","status":"in_progress",
                                "rawInput":{"command":"sleep 5"}}}}),
                );
            }
            HarnessKind::Codex => unreachable!(),
        }

        let mut tailer = fresh_tailer(kind);
        let first = tailer.poll(&events);
        let opened = tool_item(&first.items);
        let expected_name = opened_name(opened);
        let checkpoint = tailer.checkpoint();
        assert_eq!(checkpoint.pending.len(), 1, "{kind:?}");

        let mut restored = ActivityTailer::new(kind, checkpoint);
        assert!(restored.poll(&events).items.is_empty(), "{kind:?}");

        match kind {
            HarnessKind::Claude => append(
                &events,
                &json!({
                    "type":"user",
                    "timestamp":"2026-12-17T10:00:03.000Z",
                    "message":{"content":[{"type":"tool_result","tool_use_id":"t1",
                        "content":"done","is_error":false}]}
                }),
            ),
            HarnessKind::Pi => append(
                &events,
                &json!({"type":"tool_execution_end","timestampMs":3000,
                    "toolCallId":"t1",
                    "result":{"content":[{"type":"text","text":"done"}]},
                    "isError":false}),
            ),
            HarnessKind::Acp => append(
                &events,
                &json!({"jsonrpc":"2.0","timestampMs":3000,
                    "method":"session/update","params":{"sessionId":"s1",
                        "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                            "status":"completed","rawOutput":"done"}}}),
            ),
            HarnessKind::Codex => unreachable!(),
        }
        let completed = restored.poll(&events);
        let item = tool_item(&completed.items);
        let ActivityData::ToolCall(data) = &item.data else {
            panic!("expected tool call");
        };
        assert_eq!(data.name, expected_name, "{kind:?}: name restored");
        assert_eq!(
            data.category,
            Some(protocol::ToolCallCategory::Shell),
            "{kind:?}: category restored"
        );
        let expected_timestamp = match kind {
            HarnessKind::Claude => Some(1_797_501_601_000),
            HarnessKind::Pi | HarnessKind::Acp => Some(1000),
            HarnessKind::Codex => unreachable!(),
        };
        assert_eq!(
            item.timestamp_ms, expected_timestamp,
            "{kind:?}: first-observation timestamp restored"
        );
    }
}

fn opened_name(item: &ActivityItem) -> String {
    match &item.data {
        ActivityData::ToolCall(data) => data.name.clone(),
        _ => panic!("expected tool call"),
    }
}
