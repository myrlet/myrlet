//! Human output neutralizes untrusted terminal control characters; `--json` keeps them.

use myrlet_cli::output;
use myrlet_protocol::{ActivityPage, TaskRecord};
use serde_json::json;

/// No Unicode control character survives except the two layout characters we intend.
fn assert_neutralized(text: &str) {
    assert!(
        !text
            .chars()
            .any(|character| character.is_control() && character != '\n' && character != '\t'),
        "raw terminal control character in output: {text:?}"
    );
}

fn task_record() -> TaskRecord {
    serde_json::from_value(json!({
        "id": "task_01",
        "rootTaskId": "task_01",
        "depth": 1,
        "status": "queued",
        "ownerWorkerId": null,
        "createdAtMs": 10,
        "updatedAtMs": 10,
        "finishedAtMs": null,
        "task": {
            "title": "title\u{1b}[31m\u{7f}",
            "prompt": "Run the test suite."
        },
        "blockedBy": [],
        "resultMarkdown": "line one\nline\ttwo\u{9b}2J",
        "resultSha256": "abc123",
        "resultRecordedAtMs": 20,
        "harnessSummary": "summary\u{1b}]0;x\u{7}",
        "progress": [
            {
                "index": 1,
                "title": "step\u{1b}[2K",
                "status": "running",
                "detail": "detail\u{7f}"
            }
        ],
        "activityCount": 0,
        "run": null,
        "subtree": {
            "total": 1,
            "held": 0,
            "queued": 1,
            "dispatched": 0,
            "finished": 0,
            "cancelled": 0
        }
    }))
    .unwrap()
}

#[test]
fn human_task_output_neutralizes_untrusted_controls_but_keeps_layout() {
    let record = task_record();
    let mut human = Vec::new();
    output::task_record(&mut human, &record, false).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert_neutralized(&human);
    assert!(human.contains("Title: title"), "{human}");
    assert!(human.contains('\u{FFFD}'), "{human}");
    assert!(
        human.contains("line one\n") && human.contains("line\ttwo"),
        "intended multiline rendering and tabs are preserved: {human}"
    );

    let mut encoded = Vec::new();
    output::task_record(&mut encoded, &record, true).unwrap();
    let decoded: TaskRecord = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.task.title, "title\u{1b}[31m\u{7f}");
    assert_eq!(
        decoded.result_markdown.as_deref(),
        Some("line one\nline\ttwo\u{9b}2J")
    );
    assert_eq!(
        decoded.harness_summary.as_deref(),
        Some("summary\u{1b}]0;x\u{7}")
    );
}

#[test]
fn human_activity_output_neutralizes_untrusted_controls() {
    let page: ActivityPage = serde_json::from_value(json!({
        "taskId": "task_01",
        "items": [
            { "seq": 0, "kind": "prompt", "text": "hello\u{1b}[31m\u{7f}" },
            { "seq": 1, "kind": "toolCall", "name": "Read\u{9b}", "status": "completed" }
        ],
        "nextSeq": null,
        "truncated": false
    }))
    .unwrap();

    let mut human = Vec::new();
    output::task_activity(&mut human, &page, false).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert_neutralized(&human);

    let mut encoded = Vec::new();
    output::task_activity(&mut encoded, &page, true).unwrap();
    let decoded: ActivityPage = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(
        decoded.items[0].text.as_deref(),
        Some("hello\u{1b}[31m\u{7f}")
    );
    assert_eq!(decoded.items[1].name.as_deref(), Some("Read\u{9b}"));
}
