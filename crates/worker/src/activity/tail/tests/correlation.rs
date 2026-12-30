use super::*;

use super::super::checkpoint::MAX_CORRELATION_ENTRIES;
use crate::ActivityEvent;

fn assert_command(item: &ActivityItem, output: Option<&str>) {
    assert!(matches!(
        &item.data,
        ActivityData::ToolCall(data) if data.output.as_deref() == output
    ));
}

fn assert_file_read(item: &ActivityItem) {
    assert!(matches!(&item.data, ActivityData::ToolCall(data) if data.name=="Read"));
}

#[test]
fn a_tool_start_progress_and_completion_keep_one_seq() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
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
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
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
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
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
fn a_file_change_start_and_completion_keep_identity_and_evidence() {
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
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
    let (_temp, events) = event_path();
    let mut tailer = fresh_tailer(HarnessKind::Claude);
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

fn keyed_message_event(id: &str, status: ActivityStatus) -> ActivityEvent {
    let mut event = ActivityEvent::new(ActivityData::Message(protocol::MessageData {
        role: protocol::MessageRole::Assistant,
        status,
        text: id.to_owned(),
        is_synthetic: None,
    }));
    event.key = Some(format!("message:{id}"));
    event.source_id = Some(id.to_owned());
    event
}

fn assign_events(
    tailer: &mut ActivityTailer,
    events: impl IntoIterator<Item = ActivityEvent>,
) -> ActivityBatch {
    let mut batch = ActivityBatch::default();
    let events = events.into_iter().map(|event| (event, 0)).collect();
    tailer.assign(events, &mut batch);
    batch.offset = tailer.offset;
    batch.next_seq = tailer.next_seq;
    batch
}

#[test]
fn pending_window_eviction_never_reopens_a_terminal_id() {
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    let terminal = assign_events(
        &mut tailer,
        [keyed_message_event("closed", ActivityStatus::Completed)],
    );
    assert_eq!(terminal.items.len(), 1);
    assert_eq!(terminal.items[0].seq, 0);

    let opened = assign_events(
        &mut tailer,
        (0..=MAX_CORRELATION_ENTRIES)
            .map(|index| keyed_message_event(&format!("open-{index}"), ActivityStatus::Running)),
    );
    assert_eq!(opened.items.len(), MAX_CORRELATION_ENTRIES + 1);
    assert_eq!(tailer.open.len(), MAX_CORRELATION_ENTRIES);
    assert_eq!(tailer.omitted_pending_correlations, 1);
    assert_eq!(tailer.next_seq, (MAX_CORRELATION_ENTRIES + 2) as u64);

    let checkpoint = tailer.checkpoint();
    assert_eq!(
        checkpoint.terminal,
        vec![TerminalCorrelation {
            key: "message:closed".to_owned(),
            seq: 0,
        }],
        "pending eviction must not evict the terminal tombstone"
    );
    let duplicate = assign_events(
        &mut tailer,
        [keyed_message_event("closed", ActivityStatus::Running)],
    );
    assert!(
        duplicate.items.is_empty(),
        "a late start for an accepted terminal ID must be ignored"
    );
    assert_eq!(duplicate.next_seq, checkpoint.next_seq);

    let mut restored = ActivityTailer::new(HarnessKind::Claude, persist_checkpoint(&checkpoint));
    let after_restart = assign_events(
        &mut restored,
        [keyed_message_event("closed", ActivityStatus::Completed)],
    );
    assert!(after_restart.items.is_empty());
    assert_eq!(after_restart.next_seq, checkpoint.next_seq);
}

#[test]
fn terminal_window_eviction_keeps_retained_ids_closed_across_restart() {
    let mut tailer = fresh_tailer(HarnessKind::Claude);
    let completed = assign_events(
        &mut tailer,
        (0..=MAX_CORRELATION_ENTRIES)
            .map(|index| keyed_message_event(&format!("done-{index}"), ActivityStatus::Completed)),
    );
    assert_eq!(completed.items.len(), MAX_CORRELATION_ENTRIES + 1);
    let checkpoint = tailer.checkpoint();
    assert_eq!(checkpoint.terminal.len(), MAX_CORRELATION_ENTRIES);
    assert_eq!(checkpoint.omitted_terminal_correlations, 1);
    assert_eq!(checkpoint.terminal.first().map(|entry| entry.seq), Some(1));
    assert_eq!(checkpoint.next_seq, (MAX_CORRELATION_ENTRIES + 1) as u64);

    let mut restored = ActivityTailer::new(HarnessKind::Claude, persist_checkpoint(&checkpoint));
    for id in ["done-1", &format!("done-{MAX_CORRELATION_ENTRIES}")] {
        let duplicate = assign_events(
            &mut restored,
            [keyed_message_event(id, ActivityStatus::Completed)],
        );
        assert!(
            duplicate.items.is_empty(),
            "retained tombstone {id} must not reopen after restart"
        );
        assert_eq!(duplicate.next_seq, checkpoint.next_seq);
    }
}
