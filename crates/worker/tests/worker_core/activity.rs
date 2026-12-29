//! Activity tailing resumes from the persisted checkpoint instead of replaying old items.

use std::io::Write;

use execution::{ActivityCheckpoint, ActivityTailer, HarnessKind};
use protocol::ActivityData;
use serde_json::json;

fn private_tempdir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    temp
}

fn append_events(path: &std::path::Path, value: &serde_json::Value) {
    use std::os::unix::fs::OpenOptionsExt;

    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    writeln!(file, "{value}").unwrap();
}

fn write_events(path: &std::path::Path, bytes: impl AsRef<[u8]>) {
    protocol::write_private_file_atomic(path, bytes.as_ref()).unwrap();
}

#[test]
fn activity_tailer_resumes_from_a_persisted_offset() {
    let temp = private_tempdir();
    let events = temp.path().join("events.jsonl");
    write_events(
        &events,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n",
    );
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
    let temp = private_tempdir();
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
    assert!(
        ended.items.is_empty(),
        "a plain completed Turn End is filtered from Activity"
    );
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
    let temp = private_tempdir();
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
    assert!(next.items.iter().all(|item| !matches!(
        &item.data,
        ActivityData::Lifecycle(data) if data.scope == protocol::LifecycleScope::Turn
    )));
    assert!(next
        .items
        .iter()
        .any(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "next turn")));
}

#[test]
fn restored_codex_tailer_ignores_a_duplicate_completion_of_a_finished_turn() {
    let temp = private_tempdir();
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
            "turn":{"id":"B","status":"failed","items":[]}}}),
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
        "B's substantive failed ending is retained once"
    );

    // A late completion for B must not close C or replace C's open run state.
    append_events(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":"B","status":"failed","items":[]}}}),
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

#[test]
fn empty_reasoning_creates_no_activity_rows_while_summaries_are_kept() {
    let temp = private_tempdir();

    let pi_events = temp.path().join("pi.jsonl");
    let mut pi_tailer = ActivityTailer::new(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append_events(
        &pi_events,
        &json!({"type":"message_end","message":{"role":"assistant",
            "content":[{"type":"thinking","thinking":"raw secret"}],"stopReason":"stop"}}),
    );
    assert!(
        pi_tailer.poll(&pi_events).items.is_empty(),
        "an empty Pi thinking block creates no Activity row"
    );
    append_events(
        &pi_events,
        &json!({"type":"message_end","message":{"role":"assistant",
            "content":[{"type":"thinking","summary":"Visible summary"}],"stopReason":"stop"}}),
    );
    let pi_batch = pi_tailer.poll(&pi_events);
    assert_eq!(pi_batch.items.len(), 1);
    assert!(matches!(
        &pi_batch.items[0].data,
        ActivityData::Reasoning(data)
            if data.display_summary.as_deref() == Some("Visible summary")
    ));

    let codex_events = temp.path().join("codex.jsonl");
    let mut codex_tailer = ActivityTailer::new(HarnessKind::Codex, ActivityCheckpoint::fresh());
    append_events(
        &codex_events,
        &json!({"method":"item/completed","params":{"item":{"id":"r1","type":"reasoning",
            "summary":[],"content":["raw secret"]},"threadId":"th","turnId":"tu"}}),
    );
    assert!(
        codex_tailer.poll(&codex_events).items.is_empty(),
        "an empty Codex reasoning item creates no Activity row"
    );
    append_events(
        &codex_events,
        &json!({"method":"item/completed","params":{"item":{"id":"r2","type":"reasoning",
            "summary":["Visible summary"],"content":["raw secret"]},"threadId":"th","turnId":"tu"}}),
    );
    let codex_batch = codex_tailer.poll(&codex_events);
    assert_eq!(codex_batch.items.len(), 1);
    assert!(matches!(
        &codex_batch.items[0].data,
        ActivityData::Reasoning(data)
            if data.display_summary.as_deref() == Some("Visible summary")
    ));
}
