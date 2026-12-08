//! Activity tailing resumes from the persisted checkpoint instead of replaying old items.

use myrlet_worker::{ActivityCheckpoint, ActivityTailer, HarnessKind};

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
    let offset = first.offset;

    let checkpoint = ActivityCheckpoint {
        offset,
        next_seq: 2,
        ..ActivityCheckpoint::fresh()
    };
    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    assert!(
        resumed.poll(&events).items.is_empty(),
        "no re-upload after resume"
    );
}
