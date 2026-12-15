//! Activity tailing resumes from the persisted checkpoint instead of replaying old items.

use std::io::Write;

use execution::{ActivityCheckpoint, ActivityTailer, HarnessKind};
use protocol::ActivityData;
use serde_json::json;

fn append_events(path: &std::path::Path, value: &serde_json::Value) {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{value}").unwrap();
}

#[test]
fn activity_tailer_resumes_from_a_persisted_offset() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::write(
        &events,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n",
    )
    .unwrap();
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
    let first = tailer.poll(&events);
    assert_eq!(first.items.len(), 1);
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.offset, first.offset);
    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    assert!(
        resumed.poll(&events).items.is_empty(),
        "no re-upload after resume"
    );
}

#[test]
fn restored_codex_tailer_keeps_missing_and_unknown_turn_observations_ungrouped() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = ActivityTailer::new(HarnessKind::Codex, ActivityCheckpoint::fresh());
    append_events(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
    );
    append_events(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":"current","status":"inProgress","items":[]}}}),
    );
    let initial = tailer.poll(&events);
    assert!(initial
        .items
        .iter()
        .any(|item| matches!(item.data, ActivityData::Lifecycle(_))));
    assert_eq!(tailer.facts().turn_id.as_deref(), Some("current"));

    // A restarted Worker constructs the tailer through this production path.
    let mut resumed = ActivityTailer::new(HarnessKind::Codex, tailer.checkpoint());
    append_events(
        &events,
        &json!({"method":"item/completed","params":{"threadId":"th",
            "item":{"id":"missing","type":"agentMessage","text":"missing turn id"}}}),
    );
    append_events(
        &events,
        &json!({"method":"item/completed","params":{"threadId":"th","turnId":"older",
            "item":{"id":"older","type":"agentMessage","text":"unknown turn id"}}}),
    );
    append_events(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"status":"completed","items":[]}}}),
    );
    append_events(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"older","status":"completed","items":[]}}}),
    );
    append_events(
        &events,
        &json!({"method":"item/completed","params":{"threadId":"th","turnId":"current",
            "item":{"id":"current","type":"agentMessage","text":"current turn"}}}),
    );
    let batch = resumed.poll(&events);
    assert_eq!(batch.items.len(), 1);
    assert!(matches!(
        &batch.items[0].data,
        ActivityData::Message(data) if data.text == "current turn"
    ));
    assert_eq!(resumed.facts().end_outcome, None);

    // Completing the restored current turn ends its active ownership.
    append_events(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"current","status":"completed","items":[]}}}),
    );
    let ended = resumed.poll(&events);
    assert_eq!(ended.items.len(), 1);
    assert!(matches!(
        &ended.items[0].data,
        ActivityData::Lifecycle(data)
            if data.scope == protocol::LifecycleScope::Turn
                && data.phase == protocol::LifecyclePhase::End
    ));
    assert_eq!(
        resumed.facts().end_outcome,
        Some(protocol::RunEndOutcome::Completed)
    );

    // A new turn started after the restored turn completes is registered and accepted.
    append_events(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":"next","status":"inProgress","items":[]}}}),
    );
    append_events(
        &events,
        &json!({"method":"item/completed","params":{"threadId":"th","turnId":"next",
            "item":{"id":"next","type":"agentMessage","text":"next turn"}}}),
    );
    let next = resumed.poll(&events);
    assert_eq!(resumed.facts().turn_id.as_deref(), Some("next"));
    assert_eq!(resumed.facts().end_outcome, None);
    assert!(next
        .items
        .iter()
        .any(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "next turn")));
}

#[test]
fn restored_codex_tailer_rejects_stale_turn_starts_and_responses() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let checkpoint = ActivityCheckpoint {
        facts: execution::RunFacts {
            model: Some("m".to_owned()),
            session_id: Some("th".to_owned()),
            turn_id: Some("B".to_owned()),
            end_outcome: None,
        },
        ..ActivityCheckpoint::fresh()
    };
    let mut resumed = ActivityTailer::new(HarnessKind::Codex, checkpoint);

    // A stale start notification, a stale `turn/start` reply, and A's item all stay out of
    // Activity and leave the restored current turn B in place.
    append_events(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":"A","status":"inProgress","items":[]}}}),
    );
    append_events(
        &events,
        &json!({"id":7,"result":{"turn":{"id":"A","status":"inProgress","items":[]}}}),
    );
    append_events(
        &events,
        &json!({"method":"item/completed","params":{"threadId":"th","turnId":"A",
            "item":{"id":"a","type":"agentMessage","text":"earlier turn"}}}),
    );
    let stale = resumed.poll(&events);
    assert!(stale.items.is_empty(), "stale turn A stays out of Activity");
    assert_eq!(resumed.facts().turn_id.as_deref(), Some("B"));
    assert_eq!(resumed.facts().end_outcome, None);

    // After B completes, C is registered and accepted.
    append_events(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"B","status":"completed","items":[]}}}),
    );
    append_events(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":"C","status":"inProgress","items":[]}}}),
    );
    append_events(
        &events,
        &json!({"method":"item/completed","params":{"threadId":"th","turnId":"C",
            "item":{"id":"c","type":"agentMessage","text":"next turn"}}}),
    );
    let next = resumed.poll(&events);
    assert_eq!(resumed.facts().turn_id.as_deref(), Some("C"));
    assert_eq!(resumed.facts().end_outcome, None);
    assert!(next.items.iter().any(|item| matches!(
        &item.data,
        ActivityData::Lifecycle(data)
            if data.scope == protocol::LifecycleScope::Turn
                && data.phase == protocol::LifecyclePhase::Start
    )));
    assert!(next
        .items
        .iter()
        .any(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "next turn")));
}

#[test]
fn restored_codex_tailer_ignores_a_duplicate_completion_of_a_finished_turn() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let checkpoint = ActivityCheckpoint {
        facts: execution::RunFacts {
            model: Some("m".to_owned()),
            session_id: Some("th".to_owned()),
            turn_id: Some("B".to_owned()),
            end_outcome: None,
        },
        ..ActivityCheckpoint::fresh()
    };
    let mut resumed = ActivityTailer::new(HarnessKind::Codex, checkpoint);

    append_events(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"B","status":"completed","items":[]}}}),
    );
    append_events(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":"C","status":"inProgress","items":[]}}}),
    );
    let started = resumed.poll(&events);
    assert_eq!(resumed.facts().turn_id.as_deref(), Some("C"));
    assert_eq!(resumed.facts().end_outcome, None);
    assert_eq!(
        started
            .items
            .iter()
            .filter(|item| matches!(
                &item.data,
                ActivityData::Lifecycle(data)
                    if data.scope == protocol::LifecycleScope::Turn
                        && data.phase == protocol::LifecyclePhase::End
            ))
            .count(),
        1,
        "B's completion ends a turn once"
    );

    // A late completion for B must not close C or replace C's open run state.
    append_events(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"B","status":"completed","items":[]}}}),
    );
    let finished = resumed.finish(&events);
    assert!(
        finished.items.is_empty(),
        "the duplicate completion emits no second lifecycle end: {:?}",
        finished.items
    );
    assert_eq!(resumed.facts().turn_id.as_deref(), Some("C"));
    assert_eq!(
        resumed.facts().end_outcome,
        None,
        "the active next turn does not inherit B's completed outcome"
    );
}
