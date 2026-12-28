//! Unit tests for the Activity tailer.

use super::reader::{read_new_lines, POLL_READ_LIMIT};
use super::*;
use protocol::{ActivityData, ActivityStatus, ActivityUploadRequest};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

fn append(path: &Path, value: &serde_json::Value) {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .unwrap();
    writeln!(file, "{value}").unwrap();
}

fn status(item: &ActivityItem) -> Option<ActivityStatus> {
    match &item.data {
        ActivityData::Message(data) => Some(data.status),
        ActivityData::Reasoning(data) => Some(data.status),
        ActivityData::ToolCall(data) => Some(data.status),
        ActivityData::BackgroundTask(data) => Some(data.status),
        _ => None,
    }
}

fn assert_message(item: &ActivityItem, text: &str) {
    assert!(matches!(&item.data, ActivityData::Message(data) if data.text == text));
}

fn assert_command(item: &ActivityItem, output: Option<&str>) {
    assert!(matches!(
        &item.data,
        ActivityData::ToolCall(data) if data.output.as_deref() == output
    ));
}

fn assert_file_read(item: &ActivityItem) {
    assert!(matches!(&item.data, ActivityData::ToolCall(data) if data.name=="Read"));
}

fn test_tailer(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> ActivityTailer {
    ActivityTailer::new(kind, checkpoint)
}

fn persist_checkpoint(checkpoint: &ActivityCheckpoint) -> ActivityCheckpoint {
    let directory = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = directory.path().join("activity.json");
    save_activity_checkpoint(&path, checkpoint).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert!(!bytes.is_empty(), "checkpoint file is empty");
    let restored = load_activity_checkpoint(&path).unwrap();
    assert_eq!(&restored, checkpoint);
    restored
}

#[test]
fn a_corrupt_checkpoint_is_rejected_and_a_missing_one_starts_empty() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("activity.json");
    assert_eq!(
        load_activity_checkpoint(&path).unwrap(),
        ActivityCheckpoint::fresh()
    );
    std::fs::write(&path, b"{not-json").unwrap();
    let error = load_activity_checkpoint(&path).unwrap_err();
    assert!(error.contains("corrupt Activity checkpoint"), "{error}");
    std::fs::write(
        &path,
        br#"{"offset":10,"nextSeq":5,"pending":[],"facts":{},"unexpected":true}"#,
    )
    .unwrap();
    let error = load_activity_checkpoint(&path).unwrap_err();
    assert!(error.contains("corrupt Activity checkpoint"), "{error}");
}

#[test]
fn a_tool_start_progress_and_completion_keep_one_seq() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"looking"},
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 5"}}
        ]},"parent_tool_use_id":null}),
    );
    let first = tailer.poll(&events);
    assert_eq!(first.items.len(), 2);
    assert_message(&first.items[0], "looking");
    assert_eq!(first.items[1].seq, 1);
    assert_eq!(status(&first.items[1]), Some(ActivityStatus::Running));

    append(
        &events,
        &json!({"type":"tool_progress","tool_use_id":"t1","tool_name":"Bash","elapsed_time_seconds":3}),
    );
    let progress = tailer.poll(&events);
    assert_eq!(progress.items.len(), 1);
    assert_eq!(progress.items[0].seq, 1, "progress updates the same row");
    assert_eq!(status(&progress.items[0]), Some(ActivityStatus::Running));

    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    let done = tailer.poll(&events);
    assert_eq!(done.items.len(), 1);
    assert_eq!(
        done.items[0].seq, 1,
        "the completion reuses the start's seq"
    );
    assert_eq!(status(&done.items[0]), Some(ActivityStatus::Completed));
    assert_command(&done.items[0], Some("done"));

    let end = tailer.finish(&events);
    assert!(end.items.is_empty(), "nothing is left open");
    assert!(end.ended);
}

#[test]
fn an_unpaired_start_is_re_emitted_once_as_incomplete_when_handling_ends() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Read","input":{"file_path":"a"}}
        ]},"parent_tool_use_id":null}),
    );
    assert_eq!(tailer.poll(&events).items.len(), 1);
    let end = tailer.finish(&events);
    assert_eq!(end.items.len(), 1);
    assert_eq!(end.items[0].seq, 0, "the same seq is upserted");
    assert_eq!(status(&end.items[0]), Some(ActivityStatus::Incomplete));
    assert_file_read(&end.items[0]);
    assert!(
        tailer.finish(&events).items.is_empty(),
        "finish is idempotent"
    );
}

#[test]
fn duplicate_events_do_not_create_duplicate_rows() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    let completion = json!({"type":"user","message":{"content":[
        {"type":"tool_result","tool_use_id":"t1","tool_name":"Read","content":"body","is_error":false}
    ]},"parent_tool_use_id":null});
    append(&events, &completion);
    append(&events, &completion);
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 1, "the duplicate updates the same row");
    assert_eq!(batch.items[0].seq, 0);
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
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 1);
    assert_message(&batch.items[0], "one");
    let offset = batch.offset;

    std::fs::write(
        &events,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"two\"}]},\"parent_tool_use_id\":null}\n",
    )
    .unwrap();
    let checkpoint = ActivityCheckpoint {
        offset,
        next_seq: 1,
        ..ActivityCheckpoint::fresh()
    };
    let mut resumed = test_tailer(HarnessKind::Claude, checkpoint);
    let next = resumed.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].seq, 1);
    assert_message(&next.items[0], "two");

    let upload = ActivityUploadRequest {
        run: None,
        items: next.items,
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
fn one_poll_reads_at_most_the_fixed_chunk_and_resumes_from_the_last_newline() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let body = "x\n".repeat(POLL_READ_LIMIT as usize + 1);
    std::fs::write(&events, &body).unwrap();

    let mut offset = 0;
    let mut oversized_scan = None;
    let first = read_new_lines(&events, &mut offset, &mut oversized_scan, u64::MAX)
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
    let second = read_new_lines(&events, &mut offset, &mut oversized_scan, u64::MAX)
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
    let error = read_new_lines(&events, &mut offset, &mut None, u64::MAX)
        .expect_err("an unreadable events path is reported, not swallowed");
    assert_ne!(error.kind(), std::io::ErrorKind::NotFound);
    assert_eq!(
        offset, 0,
        "a failed read does not advance the candidate offset"
    );
}

#[test]
fn a_final_read_error_is_retried_instead_of_ending() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::create_dir(&events).unwrap();
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());

    let failed = tailer.finish(&events);
    assert!(!failed.ended, "a failed final read is not EOF");
    assert_eq!(failed.offset, 0);

    std::fs::remove_dir(&events).unwrap();
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null}),
    );
    let end = tailer.finish(&events);
    assert!(end.ended, "the retry reaches EOF and finalizes");
    assert_eq!(end.items.len(), 1);
    assert_eq!(end.items[0].seq, 0);
    assert_eq!(status(&end.items[0]), Some(ActivityStatus::Incomplete));
}

#[test]
fn oversized_partial_line_keeps_its_checkpoint_until_the_newline_arrives() {
    use std::io::Write;

    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::write(&events, "x".repeat(POLL_READ_LIMIT as usize + 1)).unwrap();
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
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
    assert_message(
        &omitted.items[0],
        "[record omitted by Worker: exceeds the 4 MiB event read limit]",
    );
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.offset, POLL_READ_LIMIT + 2);

    let mut resumed = test_tailer(HarnessKind::Claude, checkpoint);
    let next = resumed.poll(&events);
    assert_eq!(next.items.len(), 1);
    assert_eq!(next.items[0].seq, 1);
    assert_message(&next.items[0], "later");
}

#[test]
fn a_checkpoint_keeps_the_open_keys_and_next_seq() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null}),
    );
    let batch = tailer.poll(&events);
    assert_eq!(batch.next_seq, 1);
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.next_seq, 1);
    assert_eq!(checkpoint.pending.len(), 1);
    assert_eq!(checkpoint.pending[0].key, "tool:t1");
    assert_eq!(checkpoint.pending[0].item.seq, 0);
}

#[test]
fn a_file_change_start_and_completion_keep_identity_and_evidence() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"e1","name":"Edit","input":{
                "file_path":"/work/a.txt","old_string":"old","new_string":"new\nline"
            }}
        ]},"parent_tool_use_id":null}),
    );
    let start = tailer.poll(&events);
    assert_eq!(start.items.len(), 1);
    assert_eq!(start.items[0].seq, 0);
    assert!(matches!(
        &start.items[0].data,
        ActivityData::ToolCall(data) if data.name=="Edit" && data.input.as_ref().unwrap().get("new_string").is_none()
    ));

    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"e1","content":"ok","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    let done = tailer.poll(&events);
    assert_eq!(done.items[0].seq, 0);
    assert!(matches!(
        &done.items[0].data,
        ActivityData::ToolCall(data) if data.name=="Edit" && data.input.as_ref().unwrap().get("new_string").is_none()
    ));
}

#[test]
fn a_failed_edit_keeps_its_error() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"e1","name":"Edit","input":{
                "file_path":"/work/a.txt","old_string":"old","new_string":"new"
            }}
        ]},"parent_tool_use_id":null}),
    );
    tailer.poll(&events);
    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"e1","content":"no match","is_error":true}
        ]},"parent_tool_use_id":null}),
    );
    let done = tailer.poll(&events);
    assert!(matches!(
        &done.items[0].data,
        ActivityData::ToolCall(data)
            if data.is_error == Some(true)
    ));
}

#[test]
fn pi_streaming_deltas_coalesce_and_an_interrupted_message_stays_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(&events, &json!({"type":"session","id":"s"}));
    append(
        &events,
        &json!({"type":"message_start","message":{"role":"assistant"}}),
    );
    append(
        &events,
        &json!({"type":"message_update","message":{"role":"assistant","content":[{"type":"text","text":"partial "}]}}),
    );
    append(
        &events,
        &json!({"type":"message_update","message":{"role":"assistant","content":[{"type":"text","text":"partial text"}]}}),
    );
    let batch = tailer.poll(&events);
    let message_rows: Vec<_> = batch
        .items
        .iter()
        .filter(|item| matches!(item.data, protocol::ActivityData::Message(_)))
        .collect();
    assert_eq!(message_rows.len(), 1, "one row for many deltas");
    assert_message(message_rows[0], "partial text");
    assert_eq!(status(message_rows[0]), Some(ActivityStatus::Running));
    let seq = message_rows[0].seq;

    let end = tailer.finish(&events);
    let final_message = end
        .items
        .iter()
        .find(|item| item.seq == seq)
        .expect("the interrupted message is re-emitted");
    assert_message(final_message, "partial text");
    assert_eq!(status(final_message), Some(ActivityStatus::Incomplete));
}

#[test]
fn pi_repeated_snapshots_do_not_append_messages() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(&events, &json!({"type":"session","id":"s"}));
    append(
        &events,
        &json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[{"type":"text","text":"done"}],
            "model":"m"
        }}),
    );
    // A transcript snapshot repeats the same message; it must not append it or its usage.
    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"assistant",
            "content":[{"type":"text","text":"done"}]
        }]}),
    );
    let batch = tailer.poll(&events);
    let messages: Vec<_> = batch
        .items
        .iter()
        .filter(|item| matches!(item.data, protocol::ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 1, "the snapshot does not add a second row");
}

#[test]
fn pi_snapshot_reconciles_a_tool_result_without_a_second_row() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"b1","toolName":"bash","args":{"command":"echo hi"}}),
    );
    let start = tailer.poll(&events);
    assert_eq!(start.items.len(), 1);
    let seq = start.items[0].seq;
    assert_eq!(status(&start.items[0]), Some(ActivityStatus::Running));

    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"user",
            "content":[{"type":"toolResult","toolCallId":"b1","content":[{"type":"text","text":"hi"}],"isError":false}]
        }]}),
    );
    let end = tailer.poll(&events);
    let completed = end
        .items
        .iter()
        .find(|item| item.seq == seq)
        .expect("the tool result completes the existing row");
    assert_eq!(status(completed), Some(ActivityStatus::Completed));
    assert!(matches!(
        &completed.data,
        ActivityData::ToolCall(data) if data.output.as_deref() == Some("hi")
    ));
    assert_eq!(
        end.items.iter().filter(|item| item.seq == seq).count(),
        1,
        "the snapshot does not add a duplicate row"
    );
}

#[test]
fn an_interrupted_tool_keeps_its_bounded_progress_and_becomes_incomplete() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"b1","toolName":"bash","args":{"command":"sleep"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"b1","partialResult":{"content":[{"type":"text","text":"waiting"}]}}),
    );
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 1, "start and progress share one row");
    let seq = batch.items[0].seq;
    assert!(matches!(
        &batch.items[0].data,
        ActivityData::ToolCall(data) if data.progress.as_deref() == Some("waiting")
    ));

    let end = tailer.finish(&events);
    let item = end
        .items
        .iter()
        .find(|item| item.seq == seq)
        .expect("the interrupted tool is re-emitted");
    assert!(matches!(
        &item.data,
        ActivityData::ToolCall(data)
            if data.status == ActivityStatus::Incomplete
                && data.progress.as_deref() == Some("waiting")
                && data.input.as_ref().unwrap()["command"] == "sleep"
    ));
}

// ---------------------------------------------------------------------------
// Restart replay: a persisted checkpoint must not duplicate items for any native Harness
// stream.
// ---------------------------------------------------------------------------

/// Run one full poll over the file and return the last batch.
fn drain(tailer: &mut ActivityTailer, events: &Path) -> ActivityBatch {
    let mut batch = tailer.poll(events);
    while !batch.is_empty() && batch.offset > 0 {
        let next = tailer.poll(events);
        if next.items.is_empty() {
            break;
        }
        batch = next;
    }
    batch
}

/// Simulate a restart: persist the candidate checkpoint, build a new tailer, and absorb the
/// accepted prefix exactly as the Worker does on startup.
fn restart(kind: HarnessKind, tailer: &ActivityTailer, _events: &Path) -> ActivityTailer {
    let checkpoint = tailer.checkpoint();
    test_tailer(kind, checkpoint)
}

#[test]
fn pi_restart_does_not_duplicate_items() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(&events, &json!({"type": "session", "id": "s"}));
    append(
        &events,
        &json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "one"}],
            "model": "m"
        }}),
    );
    let first = drain(&mut tailer, &events);
    assert!(first
        .items
        .iter()
        .any(|item| matches!(item.data, protocol::ActivityData::Message(_))));
    // Restart with the accepted prefix, then observe a second turn.
    let mut resumed = restart(HarnessKind::Pi, &tailer, &events);
    append(
        &events,
        &json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "two"}],
            "model": "m"
        }}),
    );
    let next = drain(&mut resumed, &events);
    assert_eq!(next.items.len(), 1, "only the new message is uploaded");
    assert!(matches!(
        &next.items[0].data,
        ActivityData::Message(data) if data.text == "two"
    ));
}

#[test]
fn claude_restart_does_not_duplicate_items() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
    );
    append(
        &events,
        &json!({"type":"result","subtype":"success","is_error":false,"result":"one","session_id":"s",
                "usage":{"input_tokens":10,"output_tokens":2,"cache_read_input_tokens":4,"cache_creation_input_tokens":1}}),
    );
    let first = drain(&mut tailer, &events);
    assert!(
        first
            .items
            .iter()
            .all(|item| !matches!(item.data, ActivityData::Message(_))),
        "a result record is not an Activity message"
    );
    assert!(
        first
            .items
            .iter()
            .any(|item| matches!(item.data, ActivityData::Lifecycle(_))),
        "the init still opens its Session and Turn lifecycle items"
    );

    let mut resumed = restart(HarnessKind::Claude, &tailer, &events);
    // A second turn's result adds no Activity message; the trailing text is not uploaded.
    append(
        &events,
        &json!({"type":"result","subtype":"success","is_error":false,"result":"two","session_id":"s",
                "usage":{"input_tokens":7,"output_tokens":3,"cache_read_input_tokens":2,"cache_creation_input_tokens":0}}),
    );
    let next = drain(&mut resumed, &events);
    assert!(next.items.is_empty());
    let finished = resumed.finish(&events);
    assert!(
        finished
            .items
            .iter()
            .all(|item| !matches!(item.data, protocol::ActivityData::Message(_))),
        "result records are not message items"
    );
}

#[test]
fn restart_before_the_accepted_prefix_does_not_drop_a_later_completion() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"long"}}
        ]},"parent_tool_use_id":null}),
    );
    let start = tailer.poll(&events);
    let seq = start.items[0].seq;

    let mut resumed = restart(HarnessKind::Claude, &tailer, &events);
    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    let done = resumed.poll(&events);
    assert_eq!(done.items.len(), 1);
    assert_eq!(
        done.items[0].seq, seq,
        "the completion reuses the accepted seq"
    );
    assert_eq!(status(&done.items[0]), Some(ActivityStatus::Completed));
}

#[test]
fn a_final_turn_failure_survives_restart_replay() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Codex, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
    );
    append(
        &events,
        &json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":"failed","items":[],"error":{"message":"exhausted"}}}}),
    );
    let ended = tailer.finish(&events);
    assert!(ended.ended);
    assert_eq!(
        tailer.facts().end_outcome,
        Some(protocol::RunEndOutcome::Failed)
    );

    // A restarted Worker replays the accepted prefix and derives the same observation.
    let resumed = restart(HarnessKind::Codex, &tailer, &events);
    assert_eq!(
        resumed.facts().end_outcome,
        Some(protocol::RunEndOutcome::Failed),
        "the outcome is reconstructed from durable evidence, not guessed"
    );
}

#[test]
fn an_inconclusive_ending_after_restart_reports_no_outcome() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Codex, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
    );
    append(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"tu","status":"inProgress","items":[]}}}),
    );
    tailer.poll(&events);
    assert!(tailer.checkpoint().offset > 0);
    let mut resumed = restart(HarnessKind::Codex, &tailer, &events);
    // The process is gone: the open turn never completed, so there is no conclusive ending.
    resumed.finish(&events);
    assert_eq!(resumed.facts().end_outcome, None);
}

// ---------------------------------------------------------------------------
// Round-scoped evidence: the real capture's native turns stay distinct inside one Round,
// the Round output is the complete observed assistant message (never a trailing result
// text or a bounded snapshot), parent correlation survives, and a late observation from an
// older Round never leaks into the open Round.
// ---------------------------------------------------------------------------

/// The retained Claude Code capture (two native turns plus an interrupt exchange).
const CLAUDE_CAPTURE: &str = include_str!("../../../tests/fixtures/activity/claude.jsonl");

#[test]
fn a_real_capture_with_multiple_native_turns_keeps_its_complete_round_output() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::write(&events, CLAUDE_CAPTURE).unwrap();
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    let batch = drain(&mut tailer, &events);

    assert!(
        batch.items.iter().all(|item| !matches!(
            &item.data,
            ActivityData::Lifecycle(data) if data.scope == protocol::LifecycleScope::Turn
        )),
        "plain per-LLM-step Turn boundaries are filtered from the timeline"
    );
    assert!(
        batch.items.iter().any(|item| matches!(
            &item.data,
            ActivityData::Lifecycle(data)
                if data.scope == protocol::LifecycleScope::Session
                    && data.phase == protocol::LifecyclePhase::Start
        )),
        "the Session boundary remains in the timeline"
    );

    assert!(
        batch.items.iter().any(|item| matches!(
            &item.data,
            ActivityData::Message(data) if data.text == "BYE" && data.status == ActivityStatus::Completed
        )),
        "the assistant message stays an Activity item"
    );
    assert_eq!(
        batch
            .items
            .iter()
            .filter(|item| matches!(&item.data, ActivityData::Message(data)
                if data.role == protocol::MessageRole::Assistant
                    && data.status == ActivityStatus::Completed
                    && data.text == "BYE"))
            .count(),
        1,
        "the result record adds no second message; the assistant item is retained once"
    );
}

#[test]
fn a_result_records_trailing_text_never_masquerades_as_the_round_output() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"the complete final message"}
        ]},"uuid":"u1"}),
    );
    // A `result` may carry a shortened or rewritten trailing text; it is not Activity.
    append(
        &events,
        &json!({"type":"result","subtype":"success","is_error":false,
                "result":"short tail","session_id":"s",
                "usage":{"input_tokens":1,"output_tokens":1}}),
    );
    let batch = drain(&mut tailer, &events);
    assert!(
        batch.items.iter().any(|item| matches!(
            &item.data,
            ActivityData::Message(data) if data.text == "the complete final message"
        )),
        "the assistant message is Activity; the result record is not a second copy"
    );
}

#[test]
fn nested_native_items_keep_their_parent_sequence() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"toolu_1","name":"Task","input":{"description":"sub"}}
        ]},"parent_tool_use_id":null,"uuid":"u1"}),
    );
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"text","text":"nested result"}
        ]},"parent_tool_use_id":"toolu_1","uuid":"u2"}),
    );
    let batch = tailer.poll(&events);

    let tool = batch
        .items
        .iter()
        .find(|item| matches!(&item.data, ActivityData::ToolCall(data) if data.name == "Task"))
        .expect("the parent tool call");
    let child = batch
        .items
        .iter()
        .find(|item| {
            matches!(&item.data, ActivityData::Message(data)
            if data.text == "nested result")
        })
        .expect("the nested item");
    assert_eq!(
        child.parent_seq,
        Some(tool.seq),
        "parent_tool_use_id resolves to the tool call's sequence"
    );
}

#[test]
fn late_round_one_activity_stays_on_round_one_after_round_two_begins() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    std::fs::write(&events, line("round one")).unwrap();
    let round_one_end = std::fs::metadata(&events).unwrap().len();
    boundaries.settle(&task, 1, round_one_end);
    boundaries.begin(task.clone(), 2, round_one_end);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&events)
            .unwrap();
        write!(file, "{}", line("round two")).unwrap();
    }
    let round_two_end = std::fs::metadata(&events).unwrap().len();
    boundaries.settle(&task, 2, round_two_end);

    // Only now, after Round 2 has started and settled, does Activity parse Round 1's bytes.
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh())
        .with_task_id(task)
        .with_boundaries(boundaries);
    let batch = tailer.poll(&events);
    assert_eq!(
        batch
            .items
            .iter()
            .find(
                |item| matches!(&item.data, ActivityData::Message(data) if data.text == "round one")
            )
            .expect("round one item")
            .round_number,
        Some(1)
    );
    assert_eq!(
        batch
            .items
            .iter()
            .find(
                |item| matches!(&item.data, ActivityData::Message(data) if data.text == "round two")
            )
            .expect("round two item")
            .round_number,
        Some(2)
    );
    assert_eq!(
        batch.items.iter().map(|item| item.seq).collect::<Vec<_>>(),
        (0..batch.items.len() as u64).collect::<Vec<_>>(),
        "seq stays Task-global and is never reset per Round"
    );
}

#[test]
fn an_item_with_no_provable_round_stays_unattributed() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    std::fs::write(&events, line("before any round")).unwrap();
    let before_len = std::fs::metadata(&events).unwrap().len();
    // A collector starts after this line, so the first item cannot be proven into a Round.
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, before_len);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&events)
            .unwrap();
        write!(file, "{}", line("inside round one")).unwrap();
    }
    boundaries.settle(&task, 1, std::fs::metadata(&events).unwrap().len());

    // A collector bound to another Task is ignored entirely.
    boundaries.begin(
        protocol::TaskId::new("ZZZZZZZZZZZZZZZZ").unwrap(),
        3,
        before_len,
    );

    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh())
        .with_task_id(task)
        .with_boundaries(boundaries);
    let batch = tailer.poll(&events);
    let before = batch
        .items
        .iter()
        .find(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "before any round"))
        .expect("the unproven item is kept");
    assert_eq!(
        before.round_number, None,
        "never guessed from boundary time"
    );
    let inside = batch
        .items
        .iter()
        .find(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "inside round one"))
        .expect("the covered item");
    assert_eq!(inside.round_number, Some(1));
    assert!(batch.items.iter().all(|item| item.round_number != Some(3)));
}

#[test]
fn restart_preserves_a_pending_items_round_after_the_next_round_begins() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null}),
    );
    let round_one_end = std::fs::metadata(&events).unwrap().len();
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh())
        .with_task_id(task.clone())
        .with_boundaries(boundaries.clone());
    let first = tailer.poll(&events);
    assert_eq!(first.items[0].round_number, Some(1));
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.pending.len(), 1);
    assert_eq!(checkpoint.pending[0].item.round_number, Some(1));
    assert_eq!(checkpoint.rounds.len(), 1);

    boundaries.settle(&task, 1, round_one_end);
    boundaries.begin(task.clone(), 2, round_one_end);
    append(
        &events,
        &json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
        ]},"parent_tool_use_id":null}),
    );
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&events)
            .unwrap();
        write!(file, "{}", line("round two message")).unwrap();
    }
    boundaries.settle(&task, 2, std::fs::metadata(&events).unwrap().len());

    let mut resumed = test_tailer(HarnessKind::Claude, checkpoint)
        .with_task_id(task)
        .with_boundaries(boundaries);
    let next = resumed.poll(&events);
    let completion = next
        .items
        .iter()
        .find(|item| item.seq == 0)
        .expect("the pairing completion updates the existing seq");
    assert!(matches!(
        &completion.data,
        ActivityData::ToolCall(data) if data.status == ActivityStatus::Completed
    ));
    assert_eq!(
        completion.round_number,
        Some(1),
        "a restarted or replayed item keeps its first attribution"
    );
    let message = next
        .items
        .iter()
        .find(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "round two message"))
        .expect("the new round item");
    assert_eq!(message.round_number, Some(2));
    assert_eq!(
        resumed.settled_tool_metrics(),
        vec![
            (
                1,
                RoundToolMetrics {
                    duration_ms: 0,
                    call_count: 1,
                    error_count: 0,
                },
            ),
            (2, RoundToolMetrics::default()),
        ],
        "a late completion stays in its immutable item Round; the next Round reports observed zero"
    );
}

#[test]
fn incompletely_observed_tool_ranges_report_unknown_instead_of_zero() {
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    // An older checkpoint at a nonzero offset cannot reconstruct earlier tool bytes.
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    append(
        &events,
        &json!({"type":"tool_execution_end","toolCallId":"t1","toolName":"bash","durationMs":5}),
    );
    let len = std::fs::metadata(&events).unwrap().len();
    let old_checkpoint = ActivityCheckpoint {
        offset: len,
        rounds: vec![ActivityRoundCollector {
            task_id: task.clone(),
            round_number: 1,
            start_offset: 0,
            end_offset: Some(len),
        }],
        ..ActivityCheckpoint::fresh()
    };
    let mut old = test_tailer(HarnessKind::Pi, old_checkpoint).with_task_id(task.clone());
    assert!(old.settled_tool_metrics().is_empty());

    // Bytes parsed before the Begin boundary arrived cannot prove Round tool metrics.
    let boundaries = Arc::new(RoundBoundaryStore::new());
    let mut early = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh())
        .with_task_id(task.clone())
        .with_boundaries(boundaries.clone());
    let _ = early.poll(&events);
    boundaries.begin(task.clone(), 1, 0);
    boundaries.settle(&task, 1, len);
    assert!(early.settled_tool_metrics().is_empty());

    // An omitted oversized record inside a closed Round also makes its tool range unknown.
    let temp = tempfile::tempdir().unwrap();
    let huge = temp.path().join("events.jsonl");
    let task2 = protocol::TaskId::new("ABCDEFGHJKMNPQRT").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task2.clone(), 1, 0);
    let line = format!("{}\n", "x".repeat(POLL_READ_LIMIT as usize + 8));
    std::fs::write(&huge, line).unwrap();
    let len = std::fs::metadata(&huge).unwrap().len();
    boundaries.settle(&task2, 1, len);
    let mut oversized = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh())
        .with_task_id(task2)
        .with_boundaries(boundaries);
    let _ = oversized.poll(&huge);
    let _ = oversized.poll(&huge);
    assert!(oversized.settled_tool_metrics().is_empty());
}

#[test]
fn restart_completion_uses_the_open_items_start_timestamp_for_duration() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    append(
        &events,
        &json!({"type":"assistant","timestamp":"2026-12-19T12:00:00Z","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep"}}
        ]},"parent_tool_use_id":null,"uuid":"u1"}),
    );
    let mut first = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh())
        .with_task_id(task.clone())
        .with_boundaries(boundaries.clone());
    let _ = first.poll(&events);
    let checkpoint = first.checkpoint();
    let round_end = std::fs::metadata(&events).unwrap().len();
    boundaries.settle(&task, 1, round_end);
    append(
        &events,
        &json!({"type":"user","timestamp":"2026-12-19T12:00:00.250Z","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":"done","is_error":false}
        ]},"parent_tool_use_id":null,"uuid":"u2"}),
    );
    let len = std::fs::metadata(&events).unwrap().len();
    let mut resumed = test_tailer(HarnessKind::Claude, checkpoint)
        .with_task_id(task)
        .with_boundaries(boundaries);
    let batch = resumed.poll(&events);
    let completion = batch
        .items
        .iter()
        .find(|item| item.seq == 0)
        .expect("completed tool item");
    assert!(matches!(
        &completion.data,
        ActivityData::ToolCall(data)
            if data.status == ActivityStatus::Completed
                && data.duration_ms == Some(250)
    ));
    assert!(len > round_end);
    assert_eq!(
        resumed.settled_tool_metrics(),
        vec![(
            1,
            RoundToolMetrics {
                duration_ms: 250,
                call_count: 1,
                error_count: 0,
            },
        )]
    );
}

#[test]
fn completed_tool_calls_accumulate_per_round_and_clamp_to_the_round_duration() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    let write = |values: &[serde_json::Value]| {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&events)
            .unwrap();
        for value in values {
            writeln!(file, "{value}").unwrap();
        }
    };
    write(&[
        json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{}}),
        json!({"type":"tool_execution_end","toolCallId":"t1","toolName":"bash",
               "result":{"content":[{"type":"text","text":"ok"}]},
               "isError":false,"durationMs":120}),
        json!({"type":"tool_execution_start","toolCallId":"t2","toolName":"bash","args":{}}),
        json!({"type":"tool_execution_end","toolCallId":"t2","toolName":"bash",
               "result":{"content":[{"type":"text","text":"bad"}]},
               "isError":true,"durationMs":80}),
    ]);
    let round_one_end = std::fs::metadata(&events).unwrap().len();
    boundaries.settle(&task, 1, round_one_end);
    boundaries.begin(task.clone(), 2, round_one_end);
    write(&[
        json!({"type":"tool_execution_start","toolCallId":"t3","toolName":"bash","args":{}}),
        json!({"type":"tool_execution_end","toolCallId":"t3","toolName":"bash",
               "result":{"content":[{"type":"text","text":"ok"}]},
               "isError":false,"durationMs":50}),
    ]);
    boundaries.settle(&task, 2, std::fs::metadata(&events).unwrap().len());

    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh())
        .with_task_id(task.clone())
        .with_boundaries(boundaries);
    let _ = tailer.poll(&events);
    let raw = tailer.settled_tool_metrics();
    assert_eq!(
        raw,
        vec![
            (
                1,
                RoundToolMetrics {
                    duration_ms: 200,
                    call_count: 2,
                    error_count: 1,
                },
            ),
            (
                2,
                RoundToolMetrics {
                    duration_ms: 50,
                    call_count: 1,
                    error_count: 0,
                },
            ),
        ],
        "completed tool calls accumulate per Round with errors counted separately"
    );
    assert_eq!(
        raw[0].1.clamp_duration_to(150),
        RoundToolMetrics {
            duration_ms: 150,
            call_count: 2,
            error_count: 1,
        },
        "concurrent tool durations clamp to the settled Round duration"
    );

    let restored = persist_checkpoint(&tailer.checkpoint());
    let mut resumed = test_tailer(HarnessKind::Pi, restored).with_task_id(task);
    assert_eq!(
        resumed.settled_tool_metrics(),
        raw,
        "restart preserves per-Round tool counters without re-reading old bytes"
    );
}

#[test]
fn driver_boundary_publication_does_not_wait_for_activity_drain() {
    let store = Arc::new(RoundBoundaryStore::new());
    // Hold the receive-side lock as a slow Activity drain would; publisher uses only the
    // lock-free send side.
    let held = store.received.lock().unwrap();
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    let publisher = Arc::clone(&store);
    std::thread::spawn(move || {
        let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
        publisher.begin(task.clone(), 1, 0);
        publisher.settle(&task, 1, 10);
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(std::time::Duration::from_secs(2))
        .expect("the driver boundary update never waits for Activity");
    drop(held);
    assert_eq!(store.drain_updates().len(), 2);
}

#[test]
fn malformed_utf8_does_not_shift_the_next_records_raw_boundary() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    // One invalid byte becomes a 3-byte U+FFFD in lossy decoded text, so decoded lengths
    // exceed raw `events.jsonl` byte offsets.
    let malformed = b"{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"bad\xff\"}]},\"parent_tool_use_id\":null}\n";
    std::fs::write(&events, malformed).unwrap();
    let round_one_end = malformed.len() as u64;
    let boundaries = Arc::new(RoundBoundaryStore::new());
    boundaries.begin(task.clone(), 1, 0);
    boundaries.settle(&task, 1, round_one_end);
    boundaries.begin(task.clone(), 2, round_one_end);
    {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .append(true)
            .open(&events)
            .unwrap();
        write!(file, "{}", line("after malformed")).unwrap();
    }
    boundaries.settle(&task, 2, std::fs::metadata(&events).unwrap().len());

    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh())
        .with_task_id(task)
        .with_boundaries(boundaries);
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 2, "{:?}", batch.items);
    assert!(matches!(
        &batch.items[0].data,
        ActivityData::Message(data) if data.text == "bad\u{fffd}"
    ));
    assert_eq!(batch.items[0].round_number, Some(1));
    assert!(matches!(
        &batch.items[1].data,
        ActivityData::Message(data) if data.text == "after malformed"
    ));
    assert_eq!(
        batch.items[1].round_number,
        Some(2),
        "the next record uses its raw byte offset, not the expanded lossy length"
    );
}

#[test]
fn pi_empty_final_snapshot_closes_streamed_text_without_blank_or_incomplete_rows() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(&events, &json!({"type":"session","id":"s"}));
    append(
        &events,
        &json!({"type":"message_start","message":{"role":"assistant"}}),
    );
    append(
        &events,
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"draft"}}),
    );
    append(
        &events,
        &json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[{"type":"text","text":"   "}],
            "stopReason":"stop"
        }}),
    );
    let batch = tailer.poll(&events);
    let messages: Vec<_> = batch
        .items
        .iter()
        .filter(|item| matches!(item.data, ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 1);
    assert_message(messages[0], "draft");
    assert_eq!(status(messages[0]), Some(ActivityStatus::Completed));
    let seq = messages[0].seq;

    let end = tailer.finish(&events);
    let final_message = end.items.iter().find(|item| item.seq == seq);
    assert!(
        final_message.is_none_or(|item| status(item) != Some(ActivityStatus::Incomplete)),
        "an empty final snapshot must not leave the streamed text incomplete"
    );
    assert!(!end
        .items
        .iter()
        .any(|item| matches!(item.data, ActivityData::Message(_))));
}

#[test]
fn pi_whitespace_only_assistant_deltas_never_create_a_message_row() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"message_start","message":{"role":"assistant"}}),
    );
    append(
        &events,
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":" \n\t"}}),
    );
    append(
        &events,
        &json!({"type":"message_update","assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":" \n\t"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"b1","toolName":"bash","args":{"command":"pwd"}}),
    );
    let batch = tailer.poll(&events);
    assert!(!batch
        .items
        .iter()
        .any(|item| matches!(item.data, ActivityData::Message(_))));
    assert!(batch
        .items
        .iter()
        .any(|item| matches!(item.data, ActivityData::ToolCall(_))));
}

// ---------------------------------------------------------------------------
// Restart recovery and late progress: a restored open item carries its prior wire payload,
// finalizes as incomplete without replaying the accepted prefix, and terminal observations
// are never downgraded by late progress or duplicates.
// ---------------------------------------------------------------------------

fn append_tool_start(events: &Path, kind: HarnessKind) {
    match kind {
        HarnessKind::Claude => append(
            events,
            &json!({"type":"assistant","message":{"content":[
                {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"sleep 5"}}
            ]},"parent_tool_use_id":null}),
        ),
        HarnessKind::Pi => append(
            events,
            &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
        ),
        HarnessKind::Codex => {
            append(
                events,
                &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
            );
            append(
                events,
                &json!({"method":"turn/started","params":{"threadId":"th",
                    "turn":{"id":"tu","status":"inProgress","items":[]}}}),
            );
            append(
                events,
                &json!({"method":"item/started","params":{"threadId":"th","turnId":"tu",
                    "item":{"id":"t1","type":"commandExecution","command":"sleep 5","status":"inProgress"}}}),
            );
        }
        HarnessKind::Acp => append(
            events,
            &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call","toolCallId":"t1","title":"Bash",
                    "kind":"execute","status":"in_progress","rawInput":{"command":"sleep 5"}}}}),
        ),
    }
}

fn append_tool_progress(events: &Path, kind: HarnessKind) {
    match kind {
        HarnessKind::Claude => append(
            events,
            &json!({"type":"tool_progress","tool_use_id":"t1","tool_name":"Bash","elapsed_time_seconds":3}),
        ),
        HarnessKind::Pi => append(
            events,
            &json!({"type":"tool_execution_update","toolCallId":"t1",
                "partialResult":{"content":[{"type":"text","text":"waiting"}]}}),
        ),
        HarnessKind::Codex => {}
        HarnessKind::Acp => append(
            events,
            &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                    "status":"in_progress","content":[{"type":"content",
                        "content":{"type":"text","text":"waiting"}}]}}}),
        ),
    }
}

fn append_tool_completion(events: &Path, kind: HarnessKind, is_error: bool, output: &str) {
    match kind {
        HarnessKind::Claude => append(
            events,
            &json!({"type":"user","message":{"content":[
                {"type":"tool_result","tool_use_id":"t1","content":output,"is_error":is_error}
            ]},"parent_tool_use_id":null}),
        ),
        HarnessKind::Pi => append(
            events,
            &json!({"type":"tool_execution_end","toolCallId":"t1",
                "result":{"content":[{"type":"text","text":output}]},"isError":is_error}),
        ),
        HarnessKind::Codex => append(
            events,
            &json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
                "item":{"id":"t1","type":"commandExecution",
                    "status": if is_error {"failed"} else {"completed"},
                    "aggregatedOutput":output,"exitCode": if is_error {1} else {0},
                    "durationMs":5}}}),
        ),
        HarnessKind::Acp => append(
            events,
            &json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
                "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                    "status": if is_error {"failed"} else {"completed"},
                    "rawOutput":output}}}),
        ),
    }
}

fn expected_tool(kind: HarnessKind) -> (&'static str, serde_json::Value, Option<&'static str>) {
    match kind {
        HarnessKind::Claude => ("Bash", json!({"command":"sleep 5"}), Some("elapsed 3s")),
        HarnessKind::Pi => ("bash", json!({"command":"sleep 5"}), Some("waiting")),
        HarnessKind::Codex => ("commandExecution", json!({"command":"sleep 5"}), None),
        HarnessKind::Acp => ("Bash", json!({"command":"sleep 5"}), None),
    }
}

fn tool_item(items: &[ActivityItem]) -> &ActivityItem {
    items
        .iter()
        .find(|item| matches!(item.data, ActivityData::ToolCall(_)))
        .expect("tool item")
}

#[test]
fn restored_tool_start_finalizes_incomplete_with_prior_payload_for_every_adapter() {
    let task = protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap();
    for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        let boundaries = Arc::new(RoundBoundaryStore::new());
        boundaries.begin(task.clone(), 1, 0);
        append_tool_start(&events, kind);
        append_tool_progress(&events, kind);
        let end_offset = std::fs::metadata(&events).unwrap().len();
        boundaries.settle(&task, 1, end_offset);
        boundaries.begin(task.clone(), 2, end_offset);

        let mut tailer = test_tailer(kind, ActivityCheckpoint::fresh())
            .with_task_id(task.clone())
            .with_boundaries(boundaries);
        let first = tailer.poll(&events);
        let opened = tool_item(&first.items);
        let seq = opened.seq;
        assert_eq!(opened.round_number, Some(1));
        let checkpoint = tailer.checkpoint();
        assert_eq!(checkpoint.pending.len(), 1);
        assert_eq!(checkpoint.pending[0].item.seq, seq);
        let normal_end = tailer.finish(&events);

        let mut restored_checkpoint = checkpoint.clone();
        // Recovery rebuilds boundary collectors from durable lifecycle data; the pending item
        // must keep its own payload, seq and original Round attribution in the checkpoint.
        restored_checkpoint.rounds.clear();
        let mut restored =
            test_tailer(kind, restored_checkpoint.clone()).with_task_id(task.clone());
        assert!(
            restored.poll(&events).items.is_empty(),
            "{kind:?}: the accepted prefix is not replayed"
        );
        let restored_end = restored.finish(&events);

        assert!(restored_end.ended);
        assert_eq!(
            normal_end.items, restored_end.items,
            "{kind:?}: normal finish and restored finish produce the same item"
        );
        let item = tool_item(&restored_end.items);
        assert_eq!(item.seq, seq, "{kind:?}: the original seq is kept");
        assert_eq!(
            item.round_number,
            Some(1),
            "{kind:?}: the original Round attribution is kept"
        );
        assert_eq!(status(item), Some(ActivityStatus::Incomplete));
        let (name, input, progress) = expected_tool(kind);
        assert!(matches!(
            &item.data,
            ActivityData::ToolCall(data)
                if data.name == name
                    && data.input.as_ref() == Some(&input)
                    && data.progress.as_deref() == progress
        ));
        assert_eq!(restored_end.offset, checkpoint.offset);
        assert_eq!(restored_end.next_seq, checkpoint.next_seq);
        assert!(restored.checkpoint().pending.is_empty());
    }
}

#[test]
fn completion_after_restore_keeps_prior_payload_and_finishes_without_stale_running_row() {
    for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        append_tool_start(&events, kind);
        append_tool_progress(&events, kind);

        let mut first = test_tailer(kind, ActivityCheckpoint::fresh());
        let opened = first.poll(&events);
        let seq = tool_item(&opened.items).seq;
        let checkpoint = first.checkpoint();
        assert_eq!(checkpoint.pending.len(), 1);

        let mut restored = test_tailer(kind, checkpoint.clone());
        assert!(restored.poll(&events).items.is_empty());

        append_tool_completion(&events, kind, false, "done");
        let completed = restored.poll(&events);
        assert_eq!(
            completed.items.len(),
            1,
            "{kind:?}: only the completion after the accepted prefix is uploaded"
        );
        let item = tool_item(&completed.items);
        assert_eq!(item.seq, seq, "{kind:?}: completion reuses the start seq");
        assert_eq!(status(item), Some(ActivityStatus::Completed));
        let (name, input, progress) = expected_tool(kind);
        assert!(matches!(
            &item.data,
            ActivityData::ToolCall(data)
                if data.name == name
                    && data.input.as_ref() == Some(&input)
                    && data.progress.as_deref() == progress
                    && data.output.as_deref().is_some_and(|text| text.contains("done"))
                    && data.is_error == Some(false)
        ));

        let end = restored.finish(&events);
        assert!(end.ended);
        assert!(
            end.items.is_empty(),
            "{kind:?}: a completed tool is not re-emitted as incomplete"
        );
        assert!(restored.checkpoint().pending.is_empty());
    }
}

#[test]
fn pi_late_progress_never_downgrades_a_successful_or_failed_tool() {
    for is_error in [false, true] {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
        append(
            &events,
            &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
        );
        append(
            &events,
            &json!({"type":"tool_execution_update","toolCallId":"t1",
                "partialResult":{"content":[{"type":"text","text":"waiting"}]}}),
        );
        let running = tailer.poll(&events);
        let seq = tool_item(&running.items).seq;

        append_tool_completion(&events, HarnessKind::Pi, is_error, "terminal output");
        let completed = tailer.poll(&events);
        let item = completed
            .items
            .iter()
            .find(|item| item.seq == seq)
            .expect("completion updates the same row");
        assert!(matches!(
            &item.data,
            ActivityData::ToolCall(data)
                if data.status == ActivityStatus::Completed
                    && data.is_error == Some(is_error)
                    && data.output.as_deref() == Some("terminal output")
                    && data.progress.as_deref() == Some("waiting")
        ));

        // Delayed progress, a duplicate start and a duplicate end all arrive after the
        // terminal result and must neither reopen nor overwrite it.
        append(
            &events,
            &json!({"type":"tool_execution_update","toolCallId":"t1",
                "partialResult":{"content":[{"type":"text","text":"late progress"}]}}),
        );
        append(
            &events,
            &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"other"}}),
        );
        append_tool_completion(&events, HarnessKind::Pi, !is_error, "duplicate terminal");
        append(
            &events,
            &json!({"type":"tool_execution_update","toolCallId":"t1"}),
        );
        let ignored = tailer.poll(&events);
        assert!(
            ignored.items.is_empty(),
            "late tool observations after terminal are ignored: {:?}",
            ignored.items
        );
        let end = tailer.finish(&events);
        assert!(end.ended);
        assert!(
            end.items.is_empty(),
            "the terminal result is never rewritten as incomplete"
        );
    }
}

#[test]
fn pi_duplicate_tool_events_keep_one_terminal_row_and_sequence() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"t1",
            "partialResult":{"content":[{"type":"text","text":"first progress"}]}}),
    );
    append_tool_completion(&events, HarnessKind::Pi, false, "first result");
    append_tool_completion(&events, HarnessKind::Pi, true, "duplicate result");
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"t1",
            "partialResult":{"content":[{"type":"text","text":"late progress"}]}}),
    );
    let batch = tailer.poll(&events);
    assert_eq!(batch.items.len(), 1, "duplicate events keep one row");
    let item = tool_item(&batch.items);
    assert_eq!(item.seq, 0);
    assert!(matches!(
        &item.data,
        ActivityData::ToolCall(data)
            if data.status == ActivityStatus::Completed
                && data.is_error == Some(false)
                && data.output.as_deref() == Some("first result")
                && data.progress.as_deref() == Some("first progress")
    ));

    // A later transcript snapshot repeating the completed tool result is also ignored.
    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"user",
            "content":[{"type":"toolResult","toolCallId":"t1",
                "content":[{"type":"text","text":"snapshot duplicate"}],"isError":true}]
        }]}),
    );
    let snapshot = tailer.poll(&events);
    assert!(
        snapshot.items.iter().all(|item| item.seq != 0),
        "the snapshot does not rewrite the completed tool: {:?}",
        snapshot.items
    );
    let end = tailer.finish(&events);
    assert!(end.ended);
    assert!(end.items.is_empty());
}

#[test]
fn pi_restart_keeps_terminal_correlation_tombstone_for_duplicate_start() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"echo first"}}),
    );
    append_tool_completion(&events, HarnessKind::Pi, false, "first result");
    let first = tailer.poll(&events);
    assert_eq!(first.items.len(), 1);
    let seq = first.items[0].seq;
    assert_eq!(status(&first.items[0]), Some(ActivityStatus::Completed));
    let checkpoint = tailer.checkpoint();
    assert_eq!(
        checkpoint.terminal,
        vec![TerminalCorrelation {
            key: "pi-tool:t1".into(),
            seq,
        }]
    );

    let restored = persist_checkpoint(&checkpoint);

    // Restart from the persisted JSON checkpoint and observe a duplicate start plus late
    // progress for the terminal tool.
    let mut resumed = test_tailer(HarnessKind::Pi, restored);
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"duplicate"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"t1",
            "partialResult":{"content":[{"type":"text","text":"late"}]}}),
    );
    let duplicate = resumed.poll(&events);
    assert!(
        duplicate.items.is_empty(),
        "duplicate start/progress after restart must be ignored: {:?}",
        duplicate.items
    );
    assert_eq!(duplicate.next_seq, checkpoint.next_seq);
    assert!(resumed.finish(&events).items.is_empty());
}

#[test]
fn pi_restart_keeps_terminal_correlation_tombstone_for_snapshot_result() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"echo first"}}),
    );
    append_tool_completion(&events, HarnessKind::Pi, false, "first result");
    let first = tailer.poll(&events);
    assert_eq!(first.items.len(), 1);
    let seq = first.items[0].seq;
    let checkpoint = tailer.checkpoint();
    let restored = persist_checkpoint(&checkpoint);

    let mut resumed = test_tailer(HarnessKind::Pi, restored);
    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"user",
            "content":[{"type":"toolResult","toolCallId":"t1",
                "content":[{"type":"text","text":"snapshot duplicate"}],"isError":true}]
        }]}),
    );
    let snapshot = resumed.poll(&events);
    assert!(
        snapshot
            .items
            .iter()
            .all(|item| !matches!(item.data, ActivityData::ToolCall(_))),
        "snapshot must not create a second terminal tool row: {:?}",
        snapshot.items
    );
    let after = resumed.checkpoint();
    assert_eq!(after.terminal.len(), 1);
    assert_eq!(after.terminal[0].key, "pi-tool:t1");
    assert_eq!(after.terminal[0].seq, seq);
    assert!(resumed.finish(&events).items.is_empty());
}

#[test]
fn pi_bounded_progress_is_preserved_in_the_checkpoint_and_restored_incomplete_item() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let long_progress = "x".repeat(2048);
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
    );
    append(
        &events,
        &json!({"type":"tool_execution_update","toolCallId":"t1",
            "partialResult":{"content":[{"type":"text","text":long_progress}]}}),
    );
    let running = tailer.poll(&events);
    let progress = match &tool_item(&running.items).data {
        ActivityData::ToolCall(data) => data.progress.clone().expect("bounded progress"),
        _ => unreachable!(),
    };
    assert!(
        progress.len() <= 1024,
        "progress stays bounded: {}",
        progress.len()
    );
    assert!(progress.contains("truncated"));

    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.pending.len(), 1);
    assert!(matches!(
        &checkpoint.pending[0].item.data,
        ActivityData::ToolCall(data) if data.progress.as_deref() == Some(progress.as_str())
    ));
    let serialized = serde_json::to_string(&checkpoint).unwrap();
    assert!(
        !serialized.contains(&long_progress),
        "the checkpoint stores the bounded projection, not the raw oversized progress"
    );

    let mut restored = test_tailer(HarnessKind::Pi, checkpoint);
    let end = restored.finish(&events);
    let item = tool_item(&end.items);
    assert_eq!(status(item), Some(ActivityStatus::Incomplete));
    assert!(matches!(
        &item.data,
        ActivityData::ToolCall(data) if data.progress.as_deref() == Some(progress.as_str())
    ));
}

#[test]
fn acp_checkpoint_restore_suppresses_session_load_replay() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Acp, ActivityCheckpoint::fresh());
    for record in [
        json!({"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,
            "agentCapabilities":{"loadSession":true}}}),
        json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one"}}}}),
        json!({"jsonrpc":"2.0","id":5,"result":{"stopReason":"end_turn"}}),
    ] {
        append(&events, &record);
    }
    let first = tailer.poll(&events);
    assert!(first
        .items
        .iter()
        .any(|item| matches!(&item.data, ActivityData::Message(data) if data.text == "one")));
    assert_eq!(
        tailer.facts().end_outcome,
        Some(protocol::RunEndOutcome::Completed)
    );
    let checkpoint = persist_checkpoint(&tailer.checkpoint());
    assert!(checkpoint.parser_state.is_some());

    let mut restored = test_tailer(HarnessKind::Acp, checkpoint);
    for record in [
        // Replayed history before the empty session/load response.
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"one"}}}}),
        json!({"jsonrpc":"2.0","id":7,"result":{}}),
        json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"s1",
            "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"two"}}}}),
        json!({"jsonrpc":"2.0","id":8,"result":{"stopReason":"end_turn"}}),
    ] {
        append(&events, &record);
    }
    let second = restored.poll(&events);
    let messages: Vec<_> = second
        .items
        .iter()
        .filter_map(|item| match &item.data {
            ActivityData::Message(data) => Some(data.text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        messages,
        ["two"],
        "replayed history is excluded after restore"
    );
    assert_eq!(
        restored.facts().end_outcome,
        Some(protocol::RunEndOutcome::Completed)
    );
}

#[test]
fn restored_tool_completions_preserve_category_name_and_start_timestamp() {
    for kind in [HarnessKind::Claude, HarnessKind::Pi, HarnessKind::Acp] {
        let temp = tempfile::tempdir().unwrap();
        let events = temp.path().join("events.jsonl");
        match kind {
            HarnessKind::Claude => {
                append(
                    &events,
                    &json!({
                        "type":"assistant",
                        "timestamp":"2026-12-17T10:00:01.000Z",
                        "message":{"content":[{"type":"tool_use","id":"t1","name":"Bash",
                            "input":{"command":"sleep 5"}}]}
                    }),
                );
            }
            HarnessKind::Pi => {
                append(
                    &events,
                    &json!({"type":"tool_execution_start","timestampMs":1000,
                        "toolCallId":"t1","toolName":"bash","args":{"command":"sleep 5"}}),
                );
            }
            HarnessKind::Acp => {
                append(
                    &events,
                    &json!({"jsonrpc":"2.0","id":2,"result":{"sessionId":"s1"}}),
                );
                append(
                    &events,
                    &json!({"jsonrpc":"2.0","timestampMs":1000,
                        "method":"session/update","params":{"sessionId":"s1",
                            "update":{"sessionUpdate":"tool_call","toolCallId":"t1",
                                "title":"Bash","kind":"execute","status":"in_progress",
                                "rawInput":{"command":"sleep 5"}}}}),
                );
            }
            HarnessKind::Codex => unreachable!(),
        }

        let mut tailer = test_tailer(kind, ActivityCheckpoint::fresh());
        let first = tailer.poll(&events);
        let opened = tool_item(&first.items);
        let expected_name = opened_name(opened);
        let checkpoint = tailer.checkpoint();
        assert_eq!(checkpoint.pending.len(), 1, "{kind:?}");

        let mut restored = test_tailer(kind, checkpoint);
        assert!(restored.poll(&events).items.is_empty(), "{kind:?}");

        match kind {
            HarnessKind::Claude => append(
                &events,
                &json!({
                    "type":"user",
                    "timestamp":"2026-12-17T10:00:03.000Z",
                    "message":{"content":[{"type":"tool_result","tool_use_id":"t1",
                        "content":"done","is_error":false}]}
                }),
            ),
            HarnessKind::Pi => append(
                &events,
                &json!({"type":"tool_execution_end","timestampMs":3000,
                    "toolCallId":"t1",
                    "result":{"content":[{"type":"text","text":"done"}]},
                    "isError":false}),
            ),
            HarnessKind::Acp => append(
                &events,
                &json!({"jsonrpc":"2.0","timestampMs":3000,
                    "method":"session/update","params":{"sessionId":"s1",
                        "update":{"sessionUpdate":"tool_call_update","toolCallId":"t1",
                            "status":"completed","rawOutput":"done"}}}),
            ),
            HarnessKind::Codex => unreachable!(),
        }
        let completed = restored.poll(&events);
        let item = tool_item(&completed.items);
        let ActivityData::ToolCall(data) = &item.data else {
            panic!("expected tool call");
        };
        assert_eq!(data.name, expected_name, "{kind:?}: name restored");
        assert_eq!(
            data.category,
            Some(protocol::ToolCallCategory::Shell),
            "{kind:?}: category restored"
        );
        let expected_timestamp = match kind {
            HarnessKind::Claude => Some(1_797_501_601_000),
            HarnessKind::Pi | HarnessKind::Acp => Some(1000),
            HarnessKind::Codex => unreachable!(),
        };
        assert_eq!(
            item.timestamp_ms, expected_timestamp,
            "{kind:?}: first-observation timestamp restored"
        );
    }
}

fn opened_name(item: &ActivityItem) -> String {
    match &item.data {
        ActivityData::ToolCall(data) => data.name.clone(),
        _ => panic!("expected tool call"),
    }
}
