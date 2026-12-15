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

    // A new turn started after restoration is registered and accepted.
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
    assert!(next
        .items
        .iter()
        .any(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "next turn")));
}
