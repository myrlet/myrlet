//! Claude Code stream projection: the retained capture's lifecycle, message, command, and
//! usage facts. Background tasks, reasoning, tools, and unknown input live in `claude_events`.

use protocol as p;

use super::support::{parse, CLAUDE};

#[test]
fn claude_stream_projects_native_tool_calls_and_turns() {
    let (events, facts) = parse(execution::HarnessKind::Claude, CLAUDE);

    // One Session boundary from the first `system/init`, even though the process re-emits init
    // every turn. Plain per-LLM-step Turn start/end markers are filtered out of Activity.
    assert!(matches!(
        events[0].data,
        p::ActivityData::Lifecycle(ref data)
            if data.scope == p::LifecycleScope::Session && data.phase == p::LifecyclePhase::Start
    ));
    let starts = |scope| {
        events
            .iter()
            .filter(|event| {
                matches!(event.data, p::ActivityData::Lifecycle(ref data)
                    if data.scope == scope && data.phase == p::LifecyclePhase::Start)
            })
            .count()
    };
    let ends = |scope| {
        events
            .iter()
            .filter(|event| {
                matches!(event.data, p::ActivityData::Lifecycle(ref data)
                    if data.scope == scope && data.phase == p::LifecyclePhase::End)
            })
            .count()
    };
    assert_eq!(
        starts(p::LifecycleScope::Session),
        1,
        "a repeated init does not reopen the session"
    );
    assert_eq!(
        ends(p::LifecycleScope::Session),
        0,
        "a result never ends the session"
    );
    assert_eq!(
        starts(p::LifecycleScope::Turn),
        0,
        "plain per-step Turn starts are filtered"
    );
    assert_eq!(
        ends(p::LifecycleScope::Turn),
        0,
        "plain successful per-step Turn ends are filtered"
    );

    // Assistant text, one per turn.
    let assistant_text: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::Assistant => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(assistant_text, vec!["DONE", "BYE"]);

    // Shell commands: running, then completion on the same key, for both turns.
    let command_runs: Vec<_> = events
        .iter()
        .filter(|event| matches!(&event.data, p::ActivityData::ToolCall(d) if d.name=="Bash"))
        .collect();
    assert_eq!(command_runs.len(), 4, "start and completion per turn");
    assert_eq!(command_runs[0].status, Some(p::ActivityStatus::Running));
    assert_eq!(command_runs[1].status, Some(p::ActivityStatus::Completed));
    assert!(matches!(
        &command_runs[0].data,
        p::ActivityData::ToolCall(data) if data.input.as_ref().unwrap()["command"] == "rtk echo hi"
    ));
    assert!(matches!(
        &command_runs[1].data,
        p::ActivityData::ToolCall(data) if data.output.as_deref() == Some("hi")
    ));
    assert_eq!(command_runs[0].key, command_runs[1].key);
    assert_eq!(command_runs[2].key, command_runs[3].key);

    // Thinking is metadata only: the raw reasoning never appears.
    let reasoning = events
        .iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    assert!(matches!(
        &reasoning.data,
        p::ActivityData::Reasoning(data) if data.display_summary.as_deref() == Some("Reason about the request")
    ));

    // Control exchanges and connection-state notices never become Activity or `unknown`.
    assert!(!events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(_) if event.source_type.as_deref() == Some("control_response")
            || event.source_type.as_deref() == Some("system") && event.source_subtype.as_deref() == Some("session_state_changed")
    )));

    // Replayed user inputs: the first is the startup prompt (excluded), the second is genuine.
    let user_text: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::User => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert!(
        !user_text.iter().any(|text| text.contains("echo hi")),
        "the echoed startup prompt is not Activity: {user_text:?}"
    );
    assert!(
        user_text
            .iter()
            .any(|text| text.contains("echo bye") || text.contains("[Request interrupted by user]")),
        "later genuine input is projected: {user_text:?}"
    );

    // The complete assistant message is the Round evidence; a `result` record's trailing text
    // is never projected as a second message.
    assert_eq!(
        assistant_text.iter().filter(|text| **text == "BYE").count(),
        1
    );
    assert!(events
        .iter()
        .any(|event| matches!(&event.data, p::ActivityData::Error(_))));

    assert_eq!(facts.model.as_deref(), Some("group/deepseek"));
    assert_eq!(
        facts.session_id.as_deref(),
        Some("8f92c685-eeb7-4c0a-9cd8-6c8a9d74a09d")
    );
    assert_eq!(
        facts.session_id.as_deref(),
        Some("8f92c685-eeb7-4c0a-9cd8-6c8a9d74a09d"),
        "the first init fixes the run session; later records do not move it"
    );
}

#[test]
fn claude_native_timestamps_map_from_written_at_and_timestamp() {
    use serde_json::json;

    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s",
               "written_at":"2026-12-17T10:00:00.250Z"}),
        json!({"type":"assistant","uuid":"a1","written_at":"2026-12-17T10:00:01.000Z",
        "message":{"content":[
            {"type":"text","text":"working"},
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"true"}}
        ]}}),
        json!({"type":"user","uuid":"u1","written_at":"2026-12-17T10:00:02.500Z",
        "message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"ok","is_error":false}
        ]}}),
        json!({"type":"assistant","uuid":"a2",
               "timestamp":"2026-12-17T10:00:03.000Z",
               "written_at":"1970-01-01T00:00:00.000Z",
               "message":{"content":[{"type":"text","text":"DONE"}]}}),
        json!({"type":"assistant","uuid":"unused",
               "message":{"content":[{"type":"text","text":"untimed"}]}}),
        json!({"type":"assistant","uuid":"invalid",
               "written_at":"not-a-timestamp",
               "message":{"content":[{"type":"text","text":"invalid time"}]}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);

    let init = events
        .iter()
        .find(|event| matches!(
            &event.data,
            p::ActivityData::Lifecycle(data)
                if data.scope == p::LifecycleScope::Session && data.phase == p::LifecyclePhase::Start
        ))
        .expect("session start");
    assert_eq!(init.timestamp_ms, Some(1_797_501_600_250));

    let working = events
        .iter()
        .find(|event| {
            matches!(
                &event.data,
                p::ActivityData::Message(data) if data.text == "working"
            )
        })
        .expect("assistant text");
    assert_eq!(working.timestamp_ms, Some(1_797_501_601_000));

    let tool_events: Vec<_> = events
        .iter()
        .filter(
            |event| matches!(&event.data, p::ActivityData::ToolCall(data) if data.name == "Bash"),
        )
        .collect();
    assert_eq!(tool_events.len(), 2);
    assert_eq!(tool_events[0].timestamp_ms, Some(1_797_501_601_000));
    assert_eq!(
        tool_events[1].timestamp_ms,
        Some(1_797_501_601_000),
        "completion keeps the logical tool item's native start time"
    );

    let done = events
        .iter()
        .find(|event| {
            matches!(
                &event.data,
                p::ActivityData::Message(data) if data.text == "DONE"
            )
        })
        .expect("DONE message");
    assert_eq!(
        done.timestamp_ms,
        Some(1_797_501_603_000),
        "native timestamp wins over written_at"
    );

    for text in ["untimed", "invalid time"] {
        let event = events
            .iter()
            .find(|event| {
                matches!(
                    &event.data,
                    p::ActivityData::Message(data) if data.text == text
                )
            })
            .expect("message");
        assert_eq!(event.timestamp_ms, None, "{text}");
    }
}
