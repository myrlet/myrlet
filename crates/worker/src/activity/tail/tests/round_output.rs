use super::*;

/// The retained Claude Code capture (two native turns plus an interrupt exchange).
const CLAUDE_CAPTURE: &str = include_str!("../../../../tests/fixtures/activity/claude.jsonl");

#[test]
fn a_real_capture_with_multiple_native_turns_keeps_its_complete_round_output() {
    let (_temp, events) = event_path();
    std::fs::write(&events, CLAUDE_CAPTURE).unwrap();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    let batch = drain(&mut tailer, &events);

    assert!(
        batch.items.iter().all(|item| !matches!(
            &item.data,
            ActivityData::Lifecycle(data) if data.scope == protocol::LifecycleScope::Turn
        )),
        "plain per-LLM-step Turn boundaries are filtered from the timeline"
    );
    assert!(
        batch.items.iter().any(|item| matches!(
            &item.data,
            ActivityData::Lifecycle(data)
                if data.scope == protocol::LifecycleScope::Session
                    && data.phase == protocol::LifecyclePhase::Start
        )),
        "the Session boundary remains in the timeline"
    );

    assert!(
        batch.items.iter().any(|item| matches!(
            &item.data,
            ActivityData::Message(data) if data.text == "BYE" && data.status == ActivityStatus::Completed
        )),
        "the assistant message stays an Activity item"
    );
    assert_eq!(
        batch
            .items
            .iter()
            .filter(|item| matches!(&item.data, ActivityData::Message(data)
                if data.role == protocol::MessageRole::Assistant
                    && data.status == ActivityStatus::Completed
                    && data.text == "BYE"))
            .count(),
        1,
        "the result record adds no second message; the assistant item is retained once"
    );
}

#[test]
fn a_result_records_trailing_text_never_masquerades_as_the_round_output() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"the complete final message"}
        ]},"uuid":"u1"}),
    );
    // A `result` may carry a shortened or rewritten trailing text; it is not Activity.
    append(
        &events,
        &json!({"type":"result","subtype":"success","is_error":false,
                "result":"short tail","session_id":"s",
                "usage":{"input_tokens":1,"output_tokens":1}}),
    );
    let batch = drain(&mut tailer, &events);
    assert!(
        batch.items.iter().any(|item| matches!(
            &item.data,
            ActivityData::Message(data) if data.text == "the complete final message"
        )),
        "the assistant message is Activity; the result record is not a second copy"
    );
}

#[test]
fn nested_native_items_keep_their_parent_sequence() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"toolu_1","name":"Task","input":{"description":"sub"}}
        ]},"parent_tool_use_id":null,"uuid":"u1"}),
    );
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"nested result"}
        ]},"parent_tool_use_id":"toolu_1","uuid":"u2"}),
    );
    let batch = tailer.poll(&events);

    let tool = batch
        .items
        .iter()
        .find(|item| matches!(&item.data, ActivityData::ToolCall(data) if data.name == "Task"))
        .expect("the parent tool call");
    let child = batch
        .items
        .iter()
        .find(|item| {
            matches!(&item.data, ActivityData::Message(data)
            if data.text == "nested result")
        })
        .expect("the nested item");
    assert_eq!(
        child.parent_seq,
        Some(tool.seq),
        "parent_tool_use_id resolves to the tool call's sequence"
    );
}
