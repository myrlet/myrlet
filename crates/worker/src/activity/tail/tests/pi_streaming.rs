use super::*;

#[test]
fn pi_streaming_deltas_coalesce_and_an_interrupted_message_stays_incomplete() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(&events, &json!({"type":"session","id":"s"}));
    append(
        &events,
        &json!({"type":"message_start","message":{"role":"assistant"}}),
    );
    append(
        &events,
        &json!({"type":"message_update","message":{"role":"assistant","content":[{"type":"text","text":"partial "}]}}),
    );
    append(
        &events,
        &json!({"type":"message_update","message":{"role":"assistant","content":[{"type":"text","text":"partial text"}]}}),
    );
    let batch = tailer.poll(&events);
    let message_rows: Vec<_> = batch
        .items
        .iter()
        .filter(|item| matches!(item.data, protocol::ActivityData::Message(_)))
        .collect();
    assert_eq!(message_rows.len(), 1, "one row for many deltas");
    assert_message(message_rows[0], "partial text");
    assert_eq!(status(message_rows[0]), Some(ActivityStatus::Running));
    let seq = message_rows[0].seq;

    let end = tailer.finish(&events);
    let final_message = end
        .items
        .iter()
        .find(|item| item.seq == seq)
        .expect("the interrupted message is re-emitted");
    assert_message(final_message, "partial text");
    assert_eq!(status(final_message), Some(ActivityStatus::Incomplete));
}

#[test]
fn pi_repeated_snapshots_do_not_append_messages() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(&events, &json!({"type":"session","id":"s"}));
    append(
        &events,
        &json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[{"type":"text","text":"done"}],
            "model":"m"
        }}),
    );
    // A transcript snapshot repeats the same message; it must not append it or its usage.
    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"assistant",
            "content":[{"type":"text","text":"done"}]
        }]}),
    );
    let batch = tailer.poll(&events);
    let messages: Vec<_> = batch
        .items
        .iter()
        .filter(|item| matches!(item.data, protocol::ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 1, "the snapshot does not add a second row");
}

#[test]
fn pi_snapshot_reconciles_a_tool_result_without_a_second_row() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"b1","toolName":"bash","args":{"command":"echo hi"}}),
    );
    let start = tailer.poll(&events);
    assert_eq!(start.items.len(), 1);
    let seq = start.items[0].seq;
    assert_eq!(status(&start.items[0]), Some(ActivityStatus::Running));

    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"user",
            "content":[{"type":"toolResult","toolCallId":"b1","content":[{"type":"text","text":"hi"}],"isError":false}]
        }]}),
    );
    let end = tailer.poll(&events);
    let completed = end
        .items
        .iter()
        .find(|item| item.seq == seq)
        .expect("the tool result completes the existing row");
    assert_eq!(status(completed), Some(ActivityStatus::Completed));
    assert!(matches!(
        &completed.data,
        ActivityData::ToolCall(data) if data.output.as_deref() == Some("hi")
    ));
    assert_eq!(
        end.items.iter().filter(|item| item.seq == seq).count(),
        1,
        "the snapshot does not add a duplicate row"
    );
}

#[test]
fn an_interrupted_tool_keeps_its_bounded_progress_and_becomes_incomplete() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"b1","toolName":"bash","args":{"command":"sleep"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"b1","partialResult":{"content":[{"type":"text","text":"waiting"}]}}),
    );
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 1, "start and progress share one row");
    let seq = batch.items[0].seq;
    assert!(matches!(
        &batch.items[0].data,
        ActivityData::ToolCall(data) if data.progress.as_deref() == Some("waiting")
    ));

    let end = tailer.finish(&events);
    let item = end
        .items
        .iter()
        .find(|item| item.seq == seq)
        .expect("the interrupted tool is re-emitted");
    assert!(matches!(
        &item.data,
        ActivityData::ToolCall(data)
            if data.status == ActivityStatus::Incomplete
                && data.progress.as_deref() == Some("waiting")
                && data.input.as_ref().unwrap()["command"] == "sleep"
    ));
}

#[test]
fn pi_empty_final_snapshot_closes_streamed_text_without_blank_or_incomplete_rows() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(&events, &json!({"type":"session","id":"s"}));
    append(
        &events,
        &json!({"type":"message_start","message":{"role":"assistant"}}),
    );
    append(
        &events,
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"draft"}}),
    );
    append(
        &events,
        &json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[{"type":"text","text":"   "}],
            "stopReason":"stop"
        }}),
    );
    let batch = tailer.poll(&events);
    let messages: Vec<_> = batch
        .items
        .iter()
        .filter(|item| matches!(item.data, ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 1);
    assert_message(messages[0], "draft");
    assert_eq!(status(messages[0]), Some(ActivityStatus::Completed));
    let seq = messages[0].seq;

    let end = tailer.finish(&events);
    let final_message = end.items.iter().find(|item| item.seq == seq);
    assert!(
        final_message.is_none_or(|item| status(item) != Some(ActivityStatus::Incomplete)),
        "an empty final snapshot must not leave the streamed text incomplete"
    );
    assert!(!end
        .items
        .iter()
        .any(|item| matches!(item.data, ActivityData::Message(_))));
}

#[test]
fn pi_whitespace_only_assistant_deltas_never_create_a_message_row() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Pi);
    append(
        &events,
        &json!({"type":"message_start","message":{"role":"assistant"}}),
    );
    append(
        &events,
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":" \n\t"}}),
    );
    append(
        &events,
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":" \n\t"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"b1","toolName":"bash","args":{"command":"pwd"}}),
    );
    let batch = tailer.poll(&events);
    assert!(!batch
        .items
        .iter()
        .any(|item| matches!(item.data, ActivityData::Message(_))));
    assert!(batch
        .items
        .iter()
        .any(|item| matches!(item.data, ActivityData::ToolCall(_))));
}
