use serde_json::json;

use protocol as p;

use crate::activity::RunFacts;
use crate::harness::pi::activity::PiParser;

fn push_all(
    parser: &mut PiParser,
    events: &[serde_json::Value],
) -> Vec<crate::activity::ActivityEvent> {
    let mut facts = RunFacts::default();
    let mut out = Vec::new();
    for event in events {
        parser.push(event, &mut facts, &mut out);
    }
    out
}

#[test]
fn a_late_message_snapshot_cannot_downgrade_a_completed_tool() {
    let mut parser = PiParser::new();
    let out = push_all(
        &mut parser,
        &[
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"toolcall_end","contentIndex":0,"toolCall":{"type":"toolCall","id":"t1","name":"bash","arguments":{"command":"echo hi"}}}}),
            json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"echo hi"}}),
            json!({"type":"tool_execution_end","toolCallId":"t1","toolName":"bash","result":{"content":[{"type":"text","text":"hi"}]},"isError":false,"durationMs":5}),
            // A later full-message snapshot re-observes the same tool block after completion.
            json!({"type":"message_update","message":{"role":"assistant","content":[{"type":"toolCall","id":"t1","name":"bash","arguments":{"command":"echo hi"}}]}}),
        ],
    );

    let statuses: Vec<_> = out
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) => Some(data.status),
            _ => None,
        })
        .collect();
    assert!(
        statuses.contains(&p::ActivityStatus::Completed),
        "the completed observation is present: {statuses:?}"
    );
    let completed = statuses
        .iter()
        .position(|status| *status == p::ActivityStatus::Completed)
        .unwrap();
    assert!(
        statuses[completed..]
            .iter()
            .all(|status| *status == p::ActivityStatus::Completed),
        "no later snapshot may reopen or downgrade the terminal row: {statuses:?}"
    );
}

#[test]
fn a_resumed_message_update_without_a_message_snapshot_stays_assistant() {
    let mut parser = PiParser::new();
    let out = push_all(
        &mut parser,
        &[
            // After a restart the tailer resumes mid-message, after `message_start`; the RPC
            // update carries only `assistantMessageEvent` and no `message` object.
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"after restart"}}),
            json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"after restart"}],"stopReason":"stop","timestamp":5000}}),
        ],
    );

    let messages: Vec<_> = out
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some(data),
            _ => None,
        })
        .collect();
    assert!(
        messages
            .iter()
            .any(|data| data.text == "after restart" && data.status == p::ActivityStatus::Completed),
        "the resumed assistant message is projected, not suppressed as startup input: {messages:?}"
    );
}
