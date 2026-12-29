//! Unit tests for the Activity tailer.

mod boundaries;
mod correlation;
mod metrics;
mod pi_streaming;
mod pi_tools;
mod reading;
mod replay;
mod round_output;
mod tool_restore;

use super::reader::{read_new_lines, POLL_READ_LIMIT};
use super::*;
use protocol::{ActivityData, ActivityStatus, ActivityUploadRequest};
use serde_json::json;
use std::path::Path;
use std::sync::Arc;

fn append(path: &Path, value: &serde_json::Value) {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    writeln!(file, "{value}").unwrap();
}

fn write_events(path: &Path, bytes: impl AsRef<[u8]>) {
    protocol::write_private_file_atomic(path, bytes.as_ref()).unwrap();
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

fn fresh_tailer(kind: HarnessKind) -> ActivityTailer {
    ActivityTailer::new(kind, ActivityCheckpoint::fresh())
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

fn tool_item(items: &[ActivityItem]) -> &ActivityItem {
    items
        .iter()
        .find(|item| matches!(item.data, ActivityData::ToolCall(_)))
        .expect("tool item")
}

fn event_path() -> (tempfile::TempDir, std::path::PathBuf) {
    use std::os::unix::fs::PermissionsExt;

    let temp = tempfile::tempdir().unwrap();
    std::fs::set_permissions(temp.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let events = temp.path().join("events.jsonl");
    (temp, events)
}
