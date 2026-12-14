//! Unit tests for the Activity tailer.

use super::*;
use protocol::{ActivityData, ActivityStatus, ActivityUploadRequest};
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

/// A tailer whose first Round is already open at byte 0, so a direct file poll (with no
/// driver signal) still reads and attributes the fixture bytes.
fn test_tailer(kind: HarnessKind, checkpoint: ActivityCheckpoint) -> ActivityTailer {
    let mut tailer = ActivityTailer::new(kind, checkpoint);
    if tailer.open_round().is_none() {
        tailer.begin_round(1, 0);
    }
    tailer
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
    assert_eq!(checkpoint.pending[0].seq, 0);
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
fn pi_repeated_snapshots_do_not_append_messages_or_double_count_usage() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(&events, &json!({"type":"session","id":"s"}));
    append(
        &events,
        &json!({"type":"message_end","message":{
            "role":"assistant",
            "content":[{"type":"text","text":"done"}],
            "model":"m",
            "usage":{"input":10,"output":2}
        }}),
    );
    // A transcript snapshot repeats the same message; it must not append it or its usage.
    append(
        &events,
        &json!({"type":"agent_end","messages":[{
            "role":"assistant",
            "content":[{"type":"text","text":"done"}],
            "usage":{"input":10,"output":2}
        }]}),
    );
    let batch = tailer.poll(&events);
    let messages: Vec<_> = batch
        .items
        .iter()
        .filter(|item| matches!(item.data, protocol::ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 1, "the snapshot does not add a second row");
    assert_eq!(
        tailer.facts().usage,
        protocol::Usage {
            input_tokens: Some(10),
            output_tokens: Some(2),
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        },
        "usage is counted once"
    );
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
// Restart replay: a persisted checkpoint must not double-count usage or duplicate
// items for any native Harness stream.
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

fn assert_pi_usage(
    tailer: &ActivityTailer,
    input: u64,
    output: u64,
    cache_read: u64,
    cache_write: u64,
) {
    let usage = tailer.facts().usage;
    assert_eq!(usage.input_tokens, Some(input));
    assert_eq!(usage.output_tokens, Some(output));
    assert_eq!(usage.cache_read_tokens, Some(cache_read));
    assert_eq!(usage.cache_write_tokens, Some(cache_write));
}

#[test]
fn pi_restart_preserves_usage_and_does_not_duplicate_items() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Pi, ActivityCheckpoint::fresh());
    append(&events, &json!({"type": "session", "id": "s"}));
    append(
        &events,
        &json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "one"}],
            "model": "m",
            "usage": {"input": 10, "output": 2, "cacheRead": 3, "cacheWrite": 1}
        }}),
    );
    let first = drain(&mut tailer, &events);
    assert!(first
        .items
        .iter()
        .any(|item| matches!(item.data, protocol::ActivityData::Message(_))));
    assert_eq!(tailer.facts().usage.input_tokens, Some(10));

    // Restart with the accepted prefix, then observe a second turn.
    let mut resumed = restart(HarnessKind::Pi, &tailer, &events);
    assert_eq!(
        resumed.facts().usage.input_tokens,
        Some(10),
        "absorbing the accepted prefix recomputes the total once"
    );
    append(
        &events,
        &json!({"type": "message_end", "message": {
            "role": "assistant",
            "content": [{"type": "text", "text": "two"}],
            "model": "m",
            "usage": {"input": 5, "output": 1, "cacheRead": 2, "cacheWrite": 0}
        }}),
    );
    let next = drain(&mut resumed, &events);
    assert_eq!(next.items.len(), 1, "only the new message is uploaded");
    assert!(matches!(
        &next.items[0].data,
        ActivityData::Message(data) if data.text == "two"
    ));
    assert_pi_usage(&resumed, 15, 3, 5, 1);
}

#[test]
fn claude_restart_sums_result_usage_once_across_turns() {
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
    assert_eq!(resumed.facts().usage.input_tokens, Some(10));
    // A second turn's result adds to the total; the trailing text is not uploaded.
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
    let usage = resumed.facts().usage;
    assert_eq!(usage.input_tokens, Some(17));
    assert_eq!(usage.output_tokens, Some(5));
    assert_eq!(usage.cache_read_tokens, Some(6));
    assert_eq!(usage.cache_write_tokens, Some(1));
}

#[test]
fn codex_restart_counts_last_usage_once_and_ignores_the_resumed_baseline() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Codex, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
    );
    // A resumed thread's first event already carries the whole history in `total`; only
    // `last` counts.
    append(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"t0","items":[]}}}),
    );
    append(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"t1","items":[]}}}),
    );
    append(
        &events,
        &json!({"method":"thread/tokenUsage/updated","params":{"threadId":"th","turnId":"t0",
        "tokenUsage":{"total":{"totalTokens":9000,"inputTokens":9000,"cachedInputTokens":4000,"cacheWriteInputTokens":0,"outputTokens":50,"reasoningOutputTokens":7},
                      "last":{"totalTokens":9000,"inputTokens":9000,"cachedInputTokens":4000,"cacheWriteInputTokens":0,"outputTokens":50,"reasoningOutputTokens":7}}}}),
    );
    drain(&mut tailer, &events);
    assert_eq!(tailer.facts().usage.input_tokens, Some(5000));

    let mut resumed = restart(HarnessKind::Codex, &tailer, &events);
    assert_eq!(
        resumed.facts().usage.input_tokens,
        Some(5000),
        "the accepted prefix is replayed exactly once"
    );
    // A second call on the same thread: `total` grows, `last` is this call only.
    append(
        &events,
        &json!({"method":"thread/tokenUsage/updated","params":{"threadId":"th","turnId":"t1",
        "tokenUsage":{"total":{"totalTokens":15000,"inputTokens":15000,"cachedInputTokens":9000,"cacheWriteInputTokens":0,"outputTokens":80,"reasoningOutputTokens":9},
                      "last":{"totalTokens":6000,"inputTokens":6000,"cachedInputTokens":5000,"cacheWriteInputTokens":0,"outputTokens":30,"reasoningOutputTokens":2}}}}),
    );
    drain(&mut resumed, &events);
    let usage = resumed.facts().usage;
    // (9000-4000) + (6000-5000); never the successive `total`s.
    assert_eq!(usage.input_tokens, Some(6000));
    assert_eq!(usage.output_tokens, Some(80));
    assert_eq!(usage.cache_read_tokens, Some(9000));
    assert_eq!(usage.reasoning_tokens, Some(9));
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

    let turns = |phase| {
        batch
            .items
            .iter()
            .filter(|item| {
                matches!(&item.data, ActivityData::Lifecycle(data)
                    if data.scope == protocol::LifecycleScope::Turn && data.phase == phase)
            })
            .count()
    };
    assert_eq!(
        turns(protocol::LifecyclePhase::Start),
        2,
        "both native turns remain distinct inside one Round"
    );
    assert_eq!(turns(protocol::LifecyclePhase::End), 2);
    assert!(
        batch.items.iter().all(|item| item.round_number == Some(1)),
        "every observed item belongs to the open Round"
    );

    let output = tailer
        .latest_assistant(1)
        .expect("the complete final assistant message is retained");
    match &output.data {
        ActivityData::Message(data) => {
            assert_eq!(data.status, ActivityStatus::Completed);
            assert_eq!(
                data.text, "BYE",
                "the captured output is the real assistant message, not the result record"
            );
        }
        other => panic!("unexpected output item: {other:?}"),
    }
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
    drain(&mut tailer, &events);

    let output = tailer
        .latest_assistant(1)
        .expect("observed assistant output");
    assert!(
        matches!(&output.data, ActivityData::Message(data)
            if data.text == "the complete final message"),
        "a result's text never replaces the real observed message: {output:?}"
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
fn a_late_line_from_an_older_round_never_leaks_into_the_open_round() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
    tailer.begin_round(1, 0);
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[{"type":"text","text":"round one"}]},"uuid":"u1"}),
    );
    // The driver settles Round 1 and opens Round 2 before this line was drained: the line is
    // late but its byte span still belongs to Round 1.
    let round_one_end = std::fs::metadata(&events).unwrap().len();
    tailer.settle_round(1, round_one_end);
    tailer.begin_round(2, round_one_end);

    let late = tailer.poll(&events);
    assert_eq!(late.items.len(), 1);
    assert_eq!(
        late.items[0].round_number,
        Some(1),
        "the late line keeps its own Round"
    );
    assert!(
        tailer.latest_assistant(2).is_none(),
        "a late older-Round line is not the open Round's output"
    );

    append(
        &events,
        &json!({"type":"assistant","message":{"content":[{"type":"text","text":"round two"}]},"uuid":"u2"}),
    );
    tailer.poll(&events);
    let output = tailer.latest_assistant(2).expect("Round 2 output");
    assert!(matches!(&output.data, ActivityData::Message(data) if data.text == "round two"));
}

#[test]
fn round_usage_does_not_require_a_baseline_or_carry_over_missing_fields() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    for (number, input) in [(1, Some(9)), (2, None), (3, Some(0))] {
        if number > 1 {
            tailer.begin_round(number, std::fs::metadata(&path).unwrap().len());
        }
        append(
            &path,
            &json!({"type":"result","subtype":"success","usage":{"input_tokens":input}}),
        );
        let end = std::fs::metadata(&path).unwrap().len();
        tailer.poll_until(&path, end);
        tailer.settle_round(number, end);
        assert_eq!(
            tailer.round_usage(number).and_then(|u| u.input_tokens),
            input
        );
        assert_eq!(tailer.round_usage(number).is_none(), input.is_none());
    }
}

#[test]
fn codex_usage_follows_the_round_that_observed_the_native_turn() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Codex, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"method":"thread/started","params":{"thread":{"id":"th"}}}),
    );
    let turn =
        |id: &str| json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":id}}});
    let usage = |id: &str, n: u32| json!({"method":"thread/tokenUsage/updated","params":{"threadId":"th","turnId":id,"tokenUsage":{"last":{"outputTokens":n}}}});
    append(&events, &turn("a"));
    append(&events, &turn("b"));
    append(&events, &usage("a", 10));
    let first = tailer.poll(&events);
    assert_eq!(tailer.round_usage(1).unwrap().output_tokens, Some(10));
    tailer.settle_round(1, first.offset);
    tailer.begin_round(2, first.offset);
    append(&events, &turn("c"));
    append(&events, &usage("b", 90));
    append(&events, &usage("c", 4));
    tailer.poll(&events);
    assert_eq!(tailer.round_usage(2).unwrap().output_tokens, Some(4));
}

#[test]
fn an_unreached_settlement_boundary_does_not_freeze_an_earlier_message_as_the_round_output() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[{"type":"text","text":"first"}]}}),
    );
    let first_end = std::fs::metadata(&events).unwrap().len();
    let first = tailer.poll_until(&events, first_end);
    assert!(first.reached);
    assert!(matches!(
        tailer.latest_assistant(1),
        Some(ActivityItem { data: ActivityData::Message(data), .. }) if data.text == "first"
    ));

    // The driver observed a settlement boundary beyond the bytes currently flushed. The
    // earlier message is real evidence for the Round so far, but it is not a complete final
    // output: the boundary was not reached.
    let beyond = first_end + 128;
    let short = tailer.poll_until(&events, beyond);
    assert!(
        !short.reached,
        "a short final read cannot prove the boundary"
    );
    assert!(
        matches!(
            tailer.latest_assistant(1),
            Some(ActivityItem { data: ActivityData::Message(data), .. }) if data.text == "first"
        ),
        "the earlier observation is retained for display"
    );

    // Once the missing bytes arrive the same boundary is reached and the later message is
    // the Round's genuine latest output.
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[{"type":"text","text":"final"}]}}),
    );
    let end = std::fs::metadata(&events).unwrap().len();
    let settled = tailer.poll_until(&events, end);
    assert!(settled.reached);
    assert!(matches!(
        tailer.latest_assistant(1),
        Some(ActivityItem { data: ActivityData::Message(data), .. }) if data.text == "final"
    ));
}

#[test]
fn a_restored_codex_round_does_not_accept_turns_from_an_earlier_round() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut checkpoint = ActivityCheckpoint::fresh();
    // The Worker restart left Round 2 open with its native turn `current` known. Round 1's
    // turn `old` is not part of the restored attribution.
    checkpoint.open_round = Some(2);
    checkpoint.facts.session_id = Some("th".into());
    checkpoint.facts.turn_id = Some("current".into());
    let mut tailer = ActivityTailer::new(HarnessKind::Codex, checkpoint);
    assert_eq!(tailer.open_round(), Some(2));

    let item = |turn: &str, id: &str, text: &str| {
        json!({"method":"item/completed","params":{
            "threadId":"th","turnId":turn,
            "item":{"id":id,"type":"agentMessage","text":text}
        }})
    };
    append(&events, &item("old", "i-old", "from round one"));
    let old = tailer.poll(&events);
    assert!(
        old.items.is_empty(),
        "a late item from an earlier Round is omitted from the current Round"
    );

    append(
        &events,
        &json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"new"}}}),
    );
    append(&events, &item("new", "i-new", "round two work"));
    let current = tailer.poll(&events);
    assert!(
        current
            .items
            .iter()
            .any(|entry| matches!(&entry.data, ActivityData::Message(data) if data.text == "round two work")),
        "a turn started after the restart is attributed to the open Round"
    );

    // The restored current turn is also still attributable.
    append(&events, &item("current", "i-current", "current turn"));
    let current_turn = tailer.poll(&events);
    assert!(current_turn.items.iter().any(
        |entry| matches!(&entry.data, ActivityData::Message(data) if data.text == "current turn")
    ));
}

#[test]
fn malformed_telemetry_never_prevents_the_settlement_boundary_or_invents_usage() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    let mut tailer = test_tailer(HarnessKind::Claude, ActivityCheckpoint::fresh());
    // A malformed line and a malformed Usage payload are observational only.
    append(&events, &json!("not an object"));
    append(
        &events,
        &json!({"type":"assistant","message":{"content":[{"type":"text","text":"finished"}]}}),
    );
    append(
        &events,
        &json!({"type":"result","subtype":"success","result":"finished","usage":"unreadable"}),
    );
    let end = std::fs::metadata(&events).unwrap().len();
    let batch = tailer.poll_until(&events, end);
    assert!(
        batch.reached,
        "the boundary is established despite bad telemetry"
    );
    assert!(matches!(
        tailer.latest_assistant(1),
        Some(ActivityItem { data: ActivityData::Message(data), .. }) if data.text == "finished"
    ));
    assert_eq!(
        tailer.round_usage(1),
        None,
        "unreadable Usage stays absent, never zero or invented"
    );
    tailer.settle_round(1, end);
    assert_eq!(tailer.open_round(), None);
}
