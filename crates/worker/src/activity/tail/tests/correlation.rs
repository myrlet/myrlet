use super::*;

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
