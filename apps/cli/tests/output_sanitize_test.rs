//! Human output neutralizes untrusted terminal control characters; `--json` keeps them.

use myrlet::output;
use protocol::{ActivityPage, TaskRecord};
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
        "id": "R1DX502S605EFK24",
        "rootTaskId": "R1DX502S605EFK24",
        "depth": 1,
        "kind":"execution","status": "queued",
        "ownerWorkerId": null,
        "createdAtMs": 10,
        "updatedAtMs": 10,
        "finishedAtMs": null,
        "task": {
            "title": "title\u{1b}[31m\u{7f}",
            "prompt": "Run the test suite."
        },
        "blockedBy": [],
        "deliverable": {
            "summary": "summary\u{1b}]0;x\u{7}",
            "result": {
                "markdown": "line one\nline\ttwo\u{9b}2J",
                "sha256": "abc123",
                "recordedAtMs": 20
            },
            "artifacts": [],
            "links": []
        },
        "progress": [
            {
                "index": 1,
                "title": "step\u{1b}[2K",
                "status": "running",
                "estimateMin": 1,
                "detail": "detail\u{7f}"
            }
        ],
        "activityCount": 0,
        "run": null,
        "subtree": {
            "total": 1,
            "draft": 0,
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
    output::task_record(&mut human, &record).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert_neutralized(&human);
    assert!(human.contains("Title: title"), "{human}");
    assert!(human.contains('\u{FFFD}'), "{human}");
    assert!(
        human.contains("line one\n") && human.contains("line\ttwo"),
        "intended multiline rendering and tabs are preserved: {human}"
    );

    let encoded = serde_json::to_vec(&record).unwrap();
    let decoded: TaskRecord = serde_json::from_slice(&encoded).unwrap();
    assert_eq!(decoded.task.title, "title\u{1b}[31m\u{7f}");
    assert_eq!(
        decoded
            .deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("line one\nline\ttwo\u{9b}2J")
    );
    assert_eq!(
        decoded.deliverable.summary.as_deref(),
        Some("summary\u{1b}]0;x\u{7}")
    );
}

#[test]
fn human_activity_output_neutralizes_untrusted_controls() {
    let page: ActivityPage = serde_json::from_value(json!({
        "taskId": "R1DX502S605EFK24",
        "items": [
            { "seq": 0, "kind": "message",
              "data": { "role": "assistant", "status": "completed", "text": "hello\u{1b}[31m\u{7f}" } },
            { "seq": 1, "kind": "toolCall",
              "data": { "status": "completed", "name": "Read\u{9b}" } },
            { "seq": 2, "kind": "backgroundTask",
              "data": { "taskId": "background", "status": "running", "reportedStatus": "active\u{7f}" } }
        ],
        "nextSeq": null,
        "truncated": false
    }))
    .unwrap();

    let mut human = Vec::new();
    output::task_activity(&mut human, &page).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert_neutralized(&human);

    let encoded = serde_json::to_vec(&page).unwrap();
    let decoded: ActivityPage = serde_json::from_slice(&encoded).unwrap();
    assert!(matches!(
        &decoded.items[2].data,
        protocol::ActivityData::BackgroundTask(data)
            if data.reported_status.as_deref() == Some("active\u{7f}")
    ));
    assert!(matches!(
        &decoded.items[0].data,
        protocol::ActivityData::Message(data)
            if data.text == "hello\u{1b}[31m\u{7f}"
    ));
    assert!(matches!(
        &decoded.items[1].data,
        protocol::ActivityData::ToolCall(data) if data.name == "Read\u{9b}"
    ));
}

#[test]
fn local_reply_prints_the_deliverable_outcome_and_never_implies_confirmation() {
    use protocol::{DeliverableOutcome, LocalCommand, LocalReply, TaskId};

    let command = LocalCommand::Detach {
        task_id: TaskId::new("BXEGG8W34WTZTRM8"),
        artifact_id: "art_1".into(),
    };
    let mut reply = LocalReply::accepted(&command, "the Hub permanently rejected the removal");
    reply.hub_confirmed = Some(false);
    reply.deliverable_outcome = Some(DeliverableOutcome::Rejected);
    reply.artifact_id = Some("art_1".into());

    let mut human = Vec::new();
    output::local_reply(&mut human, &reply).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert!(human.contains("HubConfirmed: false"), "{human}");
    assert!(human.contains("DeliverableOutcome: rejected"), "{human}");

    let encoded = serde_json::to_value(&reply).unwrap();
    assert_eq!(encoded["hubConfirmed"], false);
    assert_eq!(encoded["deliverableOutcome"], "rejected");
}
