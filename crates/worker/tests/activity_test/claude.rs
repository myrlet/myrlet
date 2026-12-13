//! Claude Code stream projection: the retained capture's lifecycle, message, command, and
//! usage facts. Background tasks, reasoning, tools, and unknown input live in `claude_events`.

use protocol as p;

use super::support::{events, parse, summaries, usage, CLAUDE};

#[test]
fn claude_stream_projects_native_tool_calls_and_turns() {
    let (projected, facts) = parse(execution::HarnessKind::Claude, CLAUDE);
    let events = events(projected.clone());

    // One Session boundary from the first `system/init`, even though the process re-emits init
    // every turn; each turn opens and closes its own Turn boundary.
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
        2,
        "one Turn Start per re-emitted init"
    );
    assert_eq!(ends(p::LifecycleScope::Turn), 2, "one Turn End per result");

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

    // The latest successful result supplies the Summary; the earlier one is superseded.
    assert_eq!(
        summaries(&projected).last().map(String::as_str),
        Some("BYE")
    );
    assert!(events
        .iter()
        .any(|event| matches!(&event.data, p::ActivityData::Error(_))));

    assert_eq!(facts.model.as_deref(), Some("group/deepseek"));
    assert_eq!(
        facts.session_id.as_deref(),
        Some("8f92c685-eeb7-4c0a-9cd8-6c8a9d74a09d")
    );
    // Two `result.usage` deltas are summed; the interrupted turn's zero usage adds nothing.
    // Turn 1: 18201/133 + 19584 read. Turn 2: 207/101 + 37760 read.
    assert_eq!(
        facts.usage,
        usage(Some(18408), Some(234), Some(57344), Some(0), None)
    );
    assert_eq!(
        facts.session_id.as_deref(),
        Some("8f92c685-eeb7-4c0a-9cd8-6c8a9d74a09d"),
        "the first init fixes the run session; later records do not move it"
    );
}
