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
        "workerOnline": true,
        "controlAvailable": false,
        "deliverable": {
            "result": {
                "markdown": "line one\nline\ttwo\u{9b}2J",
                "sha256": "abc123",
                "recordedAtMs": 20
            },
            "artifacts": [],
            "links": []
        },
        "rounds": {
            "current": 1, "observed": 1, "settled": 0,
            "completedSteps": 0, "knownSteps": 1, "activeMs": 5, "usage": null
        },
        "activityCount": 0,
        "run": null,
        "subtree": {
            "total": 1,
            "draft": 0,
            "held": 0,
            "queued": 1,
            "starting": 0,
            "running": 0,
            "idle": 0,
            "closing": 0,
            "finished": 0,
            "failed":0,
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
    assert_eq!(decoded.rounds.current, Some(1));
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
        task_id: TaskId::new("BXEGG8W34WTZTRM8").unwrap(),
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

#[test]
fn human_capability_output_neutralizes_untrusted_descriptions() {
    let list: protocol::CapabilityListResponse = serde_json::from_value(json!({
        "capabilities": [{
            "name": "docker",
            "description": "containers\u{1b}[31m\u{7f}",
            "createdAtMs": 1
        }]
    }))
    .unwrap();
    let mut human = Vec::new();
    output::capability_list(&mut human, &list).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert_neutralized(&human);
    assert!(human.contains("containers"), "{human}");

    let added: protocol::CreateCapabilityResponse = serde_json::from_value(json!({
        "capability": {
            "name": "docker",
            "description": "containers\u{9b}2J",
            "createdAtMs": 2
        }
    }))
    .unwrap();
    let mut human = Vec::new();
    output::capability_added(&mut human, &added).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert_neutralized(&human);
    assert!(human.contains("Description: containers"), "{human}");

    let encoded = serde_json::to_value(&added).unwrap();
    assert_eq!(
        encoded["capability"]["description"], "containers\u{9b}2J",
        "--json keeps the raw structured value"
    );
}

#[test]
fn local_reply_neutralizes_dynamic_fields_in_human_output() {
    use protocol::{LocalCommand, LocalReply, TaskId};

    let command = LocalCommand::Detach {
        task_id: TaskId::new("BXEGG8W34WTZTRM8").unwrap(),
        artifact_id: "art_1".into(),
    };
    let mut reply = LocalReply::accepted(&command, "bad\u{1b}[31m outcome");
    reply.artifact_id = Some("art_\u{7f}1".into());
    reply.link_id = Some("link_\u{9b}".into());
    reply.local_sha256 = Some("sha\u{1b}".into());
    reply.hub_sha256 = Some("hub\u{7f}".into());
    reply.warnings.push("warn\u{1b}[31m".into());

    let mut human = Vec::new();
    output::local_reply(&mut human, &reply).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert_neutralized(&human);
    assert!(human.contains("Outcome: bad"), "{human}");
    assert!(human.contains("Warning: warn"), "{human}");

    let encoded = serde_json::to_value(&reply).unwrap();
    assert_eq!(encoded["outcome"], "bad\u{1b}[31m outcome");
    assert_eq!(encoded["warnings"][0], "warn\u{1b}[31m");
}

#[test]
fn human_task_list_prints_and_sanitizes_the_next_cursor() {
    let page: protocol::TaskListResponse = serde_json::from_value(json!({
        "tasks": [],
        "totalTasks": 0,
        "truncated": true,
        "nextCursor": "10:abc\u{1b}[31m"
    }))
    .unwrap();
    let mut human = Vec::new();
    output::task_list(&mut human, &page).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert_neutralized(&human);
    assert!(
        human.contains("NextCursor: 10:abc\u{FFFD}[31m"),
        "the opaque cursor is actionable in human mode: {human}"
    );

    let last: protocol::TaskListResponse = serde_json::from_value(json!({
        "tasks": [],
        "totalTasks": 0,
        "truncated": false,
        "nextCursor": null
    }))
    .unwrap();
    let mut human = Vec::new();
    output::task_list(&mut human, &last).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert!(human.contains("NextCursor: none"), "{human}");
}

#[test]
fn human_round_detail_marks_missing_tool_counts_unknown() {
    let detail: protocol::RoundDetail = serde_json::from_value(json!({
        "taskId": "R1DX502S605EFK24",
        "number": 1,
        "startedAtMs": 1000,
        "endedAtMs": 2000,
        "reason": "idle",
        "requestId": null,
        "usage": null,
        "completedSteps": 1,
        "knownSteps": 2,
        "hasResult": true,
        "progress": [],
        "result": null
    }))
    .unwrap();
    let mut human = Vec::new();
    output::round_detail(&mut human, &detail).unwrap();
    let human = String::from_utf8(human).unwrap();
    assert!(
        human.contains("Tool: duration=unknown latencyShare=unknown calls=unknown errors=unknown errorRate=unknown"),
        "{human}"
    );
}
