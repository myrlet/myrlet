//! Unit tests for the Activity tailer.
//!
//! Kept out of the production module so `tail.rs` stays focused on the tailer itself; the
//! tests use only the public tailer API and the same fixtures as before.

use super::*;
use myrlet_protocol::activity::ActivityUploadRequest;
use serde_json::json;

fn append(path: &Path, value: &serde_json::Value) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{value}").unwrap();
}

#[test]
fn tool_calls_upsert_by_seq_and_unpaired_become_unknown() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"looking"},
            {"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a"}}
        ]},"parent_tool_use_id":null}),
    );
    let first = tailer.poll(&events);
    assert_eq!(first.items.len(), 2);
    assert_eq!(first.items[0].seq, 1);
    assert_eq!(first.items[0].kind, ActivityKind::Message);
    assert_eq!(first.items[1].seq, 2);
    assert_eq!(first.items[1].status, Some(ActivityStatus::Running));

    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"body","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    let second = tailer.poll(&events);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].seq, 2, "the end replaces the running row");
    assert_eq!(second.items[0].status, Some(ActivityStatus::Completed));
    assert_eq!(second.items[0].output.as_deref(), Some("body"));

    let third = tailer.finish(&events);
    assert!(third.items.is_empty(), "nothing is left unpaired");
    assert!(third.ended);
}

#[test]
fn an_unpaired_call_is_uploaded_once_as_unknown_when_handling_ends() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null}),
    );
    assert_eq!(tailer.poll(&events).items.len(), 1);
    let end = tailer.finish(&events);
    assert_eq!(end.items.len(), 1);
    assert_eq!(end.items[0].seq, 1, "the same seq is upserted");
    assert_eq!(end.items[0].status, Some(ActivityStatus::Unknown));
    assert!(
        tailer.finish(&events).items.is_empty(),
        "finish is idempotent"
    );
}

#[test]
fn partial_lines_are_deferred_and_a_persisted_offset_resumes() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::write(
        &events,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n{\"type\":\"assis",
    )
    .unwrap();
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 1);
    assert_eq!(batch.items[0].text.as_deref(), Some("one"));
    let offset = batch.offset;

    std::fs::write(
        &events,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"two\"}]},\"parent_tool_use_id\":null}\n",
    )
    .unwrap();
    // The durable checkpoint after the first accepted upload: offset and next seq.
    let checkpoint = ActivityCheckpoint {
        offset,
        next_seq: 2,
        ..ActivityCheckpoint::fresh()
    };
    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    let next = resumed.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].seq, 2);
    assert_eq!(next.items[0].text.as_deref(), Some("two"));

    let upload = ActivityUploadRequest {
        run: None,
        items: next.items,
        harness_summary: next.summary,
    };
    assert!(serde_json::to_value(upload).unwrap()["items"].is_array());
}

fn line(text: &str) -> String {
    format!(
        "{}\n",
        json!({
            "type": "assistant",
            "message": { "content": [{ "type": "text", "text": text }] },
            "parent_tool_use_id": null,
        })
    )
}

#[test]
fn absorb_reads_only_the_accepted_prefix() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let accepted = line("accepted");
    // The file already holds much more than what the Hub accepted.
    std::fs::write(&events, format!("{accepted}{}", line("unaccepted"))).unwrap();
    let checkpoint = ActivityCheckpoint {
        offset: accepted.len() as u64,
        ..ActivityCheckpoint::fresh()
    };
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    tailer.absorb_accepted(&events);
    // The accepted line rebuilt parser state without being emitted; the unaccepted line
    // past the offset is still the tailer's to parse.
    assert_eq!(tailer.offset(), accepted.len() as u64);
    assert_eq!(tailer.facts(), &RunFacts::default());
    let next = tailer.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].text.as_deref(), Some("unaccepted"));
    assert_eq!(next.items[0].seq, 1);
}

#[test]
fn absorb_survives_a_truncated_file_and_warns() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    // The accepted offset points past the file (e.g. truncated or replaced).
    std::fs::write(&events, line("only")).unwrap();
    let checkpoint = ActivityCheckpoint {
        offset: 4096,
        ..ActivityCheckpoint::fresh()
    };
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    tailer.absorb_accepted(&events);
    // Recovery must not panic or invent state; the tailer is still usable.
    assert_eq!(tailer.offset(), 4096);
    let next = tailer.poll(&events);
    assert!(next.items.is_empty(), "nothing new past a vanished prefix");
}

#[test]
fn absorb_is_a_no_op_for_a_fresh_checkpoint() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::write(&events, line("one")).unwrap();
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
    tailer.absorb_accepted(&events);
    let next = tailer.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].text.as_deref(), Some("one"));
}
