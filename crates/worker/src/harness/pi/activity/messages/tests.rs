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

fn assistant_texts(events: &[crate::activity::ActivityEvent]) -> Vec<(String, p::ActivityStatus)> {
    events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::Assistant => {
                Some((data.text.clone(), data.status))
            }
            _ => None,
        })
        .collect()
}

/// A long stream of small text deltas past the snapshot bound does not clone and emit the
/// whole accumulated string on every delta; running snapshots stay bounded and the final
/// completion still carries every byte in order.
#[test]
fn long_pi_text_delta_stream_emits_bounded_snapshots_and_keeps_the_full_text() {
    let mut parser = PiParser::new();
    let mut events = push_all(
        &mut parser,
        &[json!({"type":"message_start","message":{"role":"assistant"}})],
    );
    let piece = "y".repeat(1024);
    for _ in 0..100 {
        events.extend(push_all(
            &mut parser,
            &[json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":piece}})],
        ));
    }
    let full = piece.repeat(100);
    events.extend(push_all(
        &mut parser,
        &[json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":full}],"stopReason":"stop"}})],
    ));

    let messages = assistant_texts(&events);
    let running: Vec<_> = messages
        .iter()
        .filter(|(_, status)| *status == p::ActivityStatus::Running)
        .collect();
    assert!(
        running.len() <= 24,
        "a 100-delta stream must not emit a snapshot per delta: {} snapshots",
        running.len()
    );
    assert!(
        running.iter().all(|(text, _)| text.len() <= 64 * 1024),
        "every running snapshot stays within the Activity text bound"
    );
    assert!(
        running.iter().any(|(text, _)| text.contains("[truncated")),
        "a snapshot past the bound is marked truncated"
    );
    let (final_text, final_status) = messages.last().expect("completed message");
    assert_eq!(*final_status, p::ActivityStatus::Completed);
    assert_eq!(*final_text, full);
}

/// Past the Activity text bound, further deltas are accumulated but no additional truncated
/// running snapshot is emitted; the completion still carries the full text.
#[test]
fn pi_deltas_past_the_text_bound_do_not_emit_more_running_snapshots() {
    let big = "a".repeat(64 * 1024 + 1024);
    let mut parser = PiParser::new();
    let mut events = push_all(
        &mut parser,
        &[
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":big}}),
        ],
    );
    for _ in 0..50 {
        events.extend(push_all(
            &mut parser,
            &[json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"b"}})],
        ));
    }
    let full = format!("{big}{}", "b".repeat(50));
    events.extend(push_all(
        &mut parser,
        &[json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":full}],"stopReason":"stop"}})],
    ));

    let messages = assistant_texts(&events);
    let running_count = messages
        .iter()
        .filter(|(_, status)| *status == p::ActivityStatus::Running)
        .count();
    assert_eq!(
        running_count, 1,
        "no running snapshot is emitted past the bound"
    );
    let (final_text, final_status) = messages.last().expect("completed message");
    assert_eq!(*final_status, p::ActivityStatus::Completed);
    assert_eq!(*final_text, full);
}

#[test]
fn streamed_text_deltas_keep_the_same_running_and_completed_output() {
    let mut parser = PiParser::new();
    let events = push_all(
        &mut parser,
        &[
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"message_update","assistantMessageEvent":{
                "type":"text_delta","contentIndex":0,"delta":"hello"
            }}),
            json!({"type":"message_update","message":{"delta":" world"}}),
            json!({"type":"message_end","message":{
                "role":"assistant",
                "content":[{"type":"text","text":"hello world!"}],
                "stopReason":"stop"
            }}),
        ],
    );

    let messages = assistant_texts(&events);
    assert_eq!(
        messages.first(),
        Some(&("hello".to_owned(), p::ActivityStatus::Running))
    );
    assert!(messages.contains(&("hello world".to_owned(), p::ActivityStatus::Running)));
    assert_eq!(
        messages.last(),
        Some(&("hello world!".to_owned(), p::ActivityStatus::Completed))
    );
}

/// Repeated streaming full-content snapshots that do not cross a threshold step do not emit
/// or clone the whole block text on every update, while the final snapshot still completes
/// the block with the authoritative content.
#[test]
fn pi_repeated_content_snapshots_emit_on_threshold_and_on_completion() {
    let mut parser = PiParser::new();
    let mut events = push_all(
        &mut parser,
        &[json!({"type":"message_start","message":{"role":"assistant"}})],
    );
    for len in 5_000..6_000 {
        let text = "z".repeat(len);
        events.extend(push_all(
            &mut parser,
            &[json!({"type":"message_update","message":{"role":"assistant","content":[{"type":"text","text":text}]}})],
        ));
    }
    let final_text = "z".repeat(6_000);
    events.extend(push_all(
        &mut parser,
        &[json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":final_text}],"stopReason":"stop"}})],
    ));

    let messages = assistant_texts(&events);
    let running: Vec<_> = messages
        .iter()
        .filter(|(_, status)| *status == p::ActivityStatus::Running)
        .collect();
    assert!(
        running.len() <= 4,
        "repeated snapshots within one threshold step must not each emit: {}",
        running.len()
    );
    let (text, status) = messages.last().expect("completed message");
    assert_eq!(*status, p::ActivityStatus::Completed);
    assert_eq!(*text, final_text);
}
