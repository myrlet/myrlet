//! Unit tests for the Activity tailer.
//!
//! Kept out of the production module so `tail.rs` stays focused on the tailer itself; the
//! tests use only the public tailer API and the same fixtures as before.

use super::*;
use myrlet_protocol::ActivityUploadRequest;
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
    assert_eq!(first.items[0].seq, 0);
    assert_eq!(first.items[0].kind, ActivityKind::Message);
    assert_eq!(first.items[1].seq, 1);
    assert_eq!(first.items[1].status, Some(ActivityStatus::Running));

    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"body","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    let second = tailer.poll(&events);
    assert_eq!(second.items.len(), 1);
    assert_eq!(second.items[0].seq, 1, "the end replaces the running row");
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
    assert_eq!(end.items[0].seq, 0, "the same seq is upserted");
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
        next_seq: 1,
        ..ActivityCheckpoint::fresh()
    };
    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    let next = resumed.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].seq, 1);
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
        next_seq: 1,
        ..ActivityCheckpoint::fresh()
    };
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    tailer.absorb_accepted(&events);
    // The accepted line rebuilt parser state without being emitted; the unaccepted line
    // past the offset is still the tailer's to parse.
    assert_eq!(tailer.checkpoint().offset, accepted.len() as u64);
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
    assert_eq!(tailer.checkpoint().offset, 4096);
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

#[test]
fn one_poll_reads_at_most_the_fixed_chunk_and_resumes_from_the_last_newline() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let body = "x\n".repeat(POLL_READ_LIMIT as usize + 1);
    std::fs::write(&events, &body).unwrap();

    let mut offset = 0;
    let mut oversized_scan = None;
    let first = read_new_lines(&events, &mut offset, &mut oversized_scan)
        .unwrap()
        .text
        .unwrap();
    assert!(
        offset <= POLL_READ_LIMIT,
        "one poll is bounded by the chunk"
    );
    assert!(offset > 0);
    assert!(first.ends_with('\n'), "the read stops at a complete line");

    let before = offset;
    let second = read_new_lines(&events, &mut offset, &mut oversized_scan)
        .unwrap()
        .text
        .unwrap();
    assert!(
        offset > before,
        "the next poll resumes after the first chunk"
    );
    assert!(second.ends_with('\n'));
}

#[test]
fn a_read_error_is_returned_instead_of_looking_like_no_new_data() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::create_dir(&events).unwrap();

    let mut offset = 0;
    let error = read_new_lines(&events, &mut offset, &mut None)
        .expect_err("an unreadable events path is reported, not swallowed");
    assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(
        offset, 0,
        "a failed read does not advance the candidate offset"
    );
}

#[test]
fn oversized_partial_line_keeps_its_checkpoint_until_the_newline_arrives() {
    use std::io::Write;

    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::write(&events, "x".repeat(POLL_READ_LIMIT as usize + 1)).unwrap();
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
    for _ in 0..2 {
        let batch = tailer.poll(&events);
        assert!(batch.items.is_empty());
        assert_eq!(
            batch.offset, 0,
            "partial oversized lines are not checkpointed"
        );
    }

    let mut file = std::fs::OpenOptions::new()
        .append(true)
        .open(&events)
        .unwrap();
    writeln!(file).unwrap();
    write!(file, "{}", line("later")).unwrap();

    let omitted = tailer.poll(&events);
    assert_eq!(omitted.items.len(), 1);
    assert!(omitted.items[0]
        .text
        .as_deref()
        .unwrap()
        .contains("exceeds the 4 MiB event read limit"));
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.offset, POLL_READ_LIMIT + 2);

    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    resumed.absorb_accepted(&events);
    let next = resumed.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].seq, 1);
    assert_eq!(next.items[0].text.as_deref(), Some("later"));
}
