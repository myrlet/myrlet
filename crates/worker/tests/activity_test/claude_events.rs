//! Claude Code native events: background tasks, reasoning projection and its bounds, tool
//! completion without a start, unknown-type grouping, write line counts, and protocol control
//! that is never Activity.

use execution::ActivityParser;
use protocol as p;
use serde_json::json;

use super::support::{assert_archive_roundtrip, events, parse, usage};

#[test]
fn claude_background_tasks_publish_and_errors_map_to_their_kinds() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"task_started","task_id":"bg1","description":"build"}),
        json!({"type":"system","subtype":"task_notification","task_id":"bg1","status":"completed","summary":"built","duration_ms":1200}),
        json!({"type":"system","subtype":"code_change_published","provider":"github","action":"published","identifier":"pr-9","url":"https://example.com/pr/9"}),
        json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom","usage":{"input_tokens":3,"output_tokens":1}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, facts) = parse(execution::HarnessKind::Claude, &stream);
    let events = events(projected);

    let task_items: Vec<_> = events
        .iter()
        .filter(|event| matches!(&event.data, p::ActivityData::BackgroundTask(_)))
        .collect();
    assert_eq!(task_items.len(), 2);
    assert_eq!(task_items[0].key, task_items[1].key);
    assert!(matches!(
        &task_items[0].data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Running && data.task_id == "bg1"
    ));
    assert!(matches!(
        &task_items[1].data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.duration_ms == Some(1200)
                && data.reported_status.as_deref() == Some("completed")
    ));

    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Notification(data)
            if data.url.as_deref() == Some("https://example.com/pr/9")
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text == "boom"
    )));
    assert_eq!(facts.usage, usage(Some(3), Some(1), None, None, None));
}

#[test]
fn claude_reasoning_keeps_emitted_text_and_the_display_summary_distinct() {
    let stream = [
        json!({"type":"assistant","message":{"content":[{
            "type":"thinking","thinking":"Visible synthetic reasoning","signature":"opaque-signature-token",
            "durationMs":840,"summary":"Plan the change"
        }]},"uuid":"u1"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning = events(projected)
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.duration_ms, Some(840));
            assert_eq!(data.text.as_deref(), Some("Visible synthetic reasoning"));
            assert_eq!(data.display_summary.as_deref(), Some("Plan the change"));
            assert_eq!(data.estimated_tokens, None);
        }
        _ => unreachable!(),
    }
    let serialized = serde_json::to_string(&reasoning.data).unwrap();
    assert!(
        serialized.contains("Visible synthetic reasoning"),
        "{serialized}"
    );
    assert!(
        !serialized.contains("opaque-signature-token"),
        "{serialized}"
    );
}

#[test]
fn claude_projects_non_redacted_thinking_text_and_ignores_redacted_blocks() {
    // A synthetic pair of native blocks: one non-redacted thinking body and one encrypted
    // redacted block. The bytes include CRLF and a final line without a newline so the archive
    // check covers byte fidelity, not a normalized rewrite.
    let raw = concat!(
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"thinking\",",
        "\"thinking\":\"Visible synthetic reasoning\",\"signature\":\"opaque-signature-token\"},",
        "{\"type\":\"redacted_thinking\",\"data\":\"encrypted-payload-token\",",
        "\"signature\":\"redacted-signature-token\"}]},\"uuid\":\"u1\"}\r\n",
        "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"DONE\"}"
    );
    let (projected, _) = parse(execution::HarnessKind::Claude, raw);
    let reasoning: Vec<_> = events(projected)
        .into_iter()
        .filter(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .collect();
    assert_eq!(reasoning.len(), 1, "the encrypted block is not Activity");
    let reasoning = &reasoning[0];
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.text.as_deref(), Some("Visible synthetic reasoning"));
            assert_eq!(data.display_summary, None);
            assert_eq!(data.duration_ms, None);
            assert_eq!(data.estimated_tokens, None);
        }
        _ => unreachable!(),
    }
    let serialized = serde_json::to_string(&reasoning.data).unwrap();
    assert!(
        !serialized.contains("opaque-signature-token"),
        "{serialized}"
    );
    assert!(
        !serialized.contains("encrypted-payload-token"),
        "{serialized}"
    );
    assert!(
        !serialized.contains("redacted-signature-token"),
        "{serialized}"
    );

    // Raw capture is independent of projection: compression preserves the exact bytes.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    std::fs::write(&path, raw.as_bytes()).unwrap();
    assert_archive_roundtrip(&path, raw);
}

#[test]
fn claude_thinking_text_is_bounded_with_an_explicit_truncation_marker() {
    const LIMIT: usize = 64 * 1024;
    let oversized = format!("{}{}", "x".repeat(LIMIT), "overflow");
    let stream = json!({"type":"assistant","message":{"content":[{
        "type":"thinking","thinking":oversized
    }]},"uuid":"u1"})
    .to_string();
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning = events(projected)
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            let text = data.text.as_deref().expect("bounded thinking text");
            assert!(
                text.len() <= LIMIT,
                "the stored field respects the 64 KiB bound"
            );
            let marker_start = text.rfind("…[truncated ").expect("an explicit marker");
            let kept = &text[..marker_start];
            assert!(
                kept.chars().all(|character| character == 'x'),
                "keeps a prefix of the emitted text"
            );
            let omitted = oversized.len() - kept.len();
            assert!(
                text.ends_with(&format!("…[truncated {omitted} bytes]")),
                "{text:?}"
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn claude_summary_only_thinking_never_becomes_emitted_text() {
    let stream = json!({"type":"assistant","message":{"content":[{
        "type":"thinking","summary":"Provider-designated summary"
    }]},"uuid":"u1"})
    .to_string();
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning = events(projected)
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.text, None);
            assert_eq!(
                data.display_summary.as_deref(),
                Some("Provider-designated summary")
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn an_unpaired_tool_start_is_emitted_running() {
    let mut parser = ActivityParser::new(execution::HarnessKind::Claude);
    let start = json!({
        "type": "assistant",
        "message": {
            "role": "assistant",
            "content": [{
                "type": "tool_use",
                "id": "toolu_x",
                "name": "Bash",
                "input": { "command": "true" }
            }]
        },
        "parent_tool_use_id": null
    });

    let events = events(parser.push_line(&start.to_string()));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].status, Some(p::ActivityStatus::Running));
    assert!(matches!(
        &events[0].data,
        p::ActivityData::Command(data) if data.command == "true"
    ));
}

#[test]
fn a_completion_without_a_start_stays_visible() {
    let mut parser = ActivityParser::new(execution::HarnessKind::Claude);
    let result = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "toolu_missing",
                "tool_name": "Read",
                "content": "orphan",
                "is_error": false
            }]
        },
        "parent_tool_use_id": null
    });

    let events = events(parser.push_line(&result.to_string()));
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0].data,
        p::ActivityData::ToolCall(data)
            if data.status == p::ActivityStatus::Completed
                && data.output.as_deref() == Some("orphan")
    ));
}

#[test]
fn repeated_unknown_native_types_share_one_item_and_grow_their_count() {
    let stream = [
        json!({"type":"mystery","subtype":"a","payload":1}),
        json!({"type":"mystery","subtype":"a","payload":2}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let unknown = events(projected);
    assert_eq!(unknown.len(), 2, "both observations are emitted");
    assert_eq!(
        unknown[0].key, unknown[1].key,
        "the same native type groups"
    );
    assert!(matches!(
        &unknown[1].data,
        p::ActivityData::Unknown(data) if data.count == 2
    ));
    assert_eq!(unknown[0].source_type.as_deref(), Some("mystery"));
}

#[test]
fn a_write_counts_a_final_unterminated_line_and_an_empty_file_as_zero() {
    let stream = [
        json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"w1","name":"Write","input":{"file_path":"a","content":"one\ntwo"}}
        ]},"parent_tool_use_id":null}),
        json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"w1","content":"ok","is_error":false}
        ]},"parent_tool_use_id":null}),
        json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"w2","name":"Write","input":{"file_path":"b","content":""}}
        ]},"parent_tool_use_id":null}),
        json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"w2","content":"ok","is_error":false}
        ]},"parent_tool_use_id":null}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let events = events(projected);
    let completed: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::FileChange(data) if data.status == p::ActivityStatus::Completed => {
                Some(data)
            }
            _ => None,
        })
        .collect();
    assert_eq!(completed.len(), 2);
    assert_eq!(completed[0].files[0].added_lines, Some(2));
    assert_eq!(completed[0].files[0].deleted_lines, Some(0));
    assert_eq!(completed[1].files[0].added_lines, Some(0));
    assert_eq!(completed[1].files[0].deleted_lines, Some(0));
}

#[test]
fn ambiguous_keyless_observations_stay_independent() {
    let stream = [
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"first"}]},"parent_tool_use_id":null}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"second"}]},"parent_tool_use_id":null}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let messages: Vec<_> = events(projected)
        .into_iter()
        .filter(|event| matches!(event.data, p::ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 2, "keyless observations are never merged");
    assert!(messages.iter().all(|event| event.key.is_none()));
}

#[test]
fn claude_control_exchanges_never_become_activity() {
    let stream = [
        json!({"type": "control_request", "request_id": "int-1",
               "request": {"subtype": "interrupt"}}),
        json!({"type": "control_response", "response": {"subtype": "success",
               "request_id": "int-1", "response": {"still_queued": []}}}),
        json!({"type": "system", "subtype": "session_state_changed", "state": "idle"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, facts) = parse(execution::HarnessKind::Claude, &stream);
    let events = events(projected);
    super::shared::assert_no_control_activity(&events);
    assert!(events.is_empty(), "no Activity from protocol records");
    assert_eq!(facts, execution::RunFacts::default());
}
