//! Global event stream replay, epoch handling, and stream fallback/resync.

use std::time::Duration;

use super::*;

#[tokio::test]
async fn global_watch_after_event_replays_from_the_requested_cursor() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![
            json!({"kind":"task.created","createdAtMs":10,"payload":{"taskId":"A"},"eventSeq":2,"epochId":"epoch-a"}),
            json!({"kind":"task.updated","createdAtMs":11,"payload":{"taskId":"A"},"eventSeq":3,"epochId":"epoch-a"}),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "--after-event", "1", "--limit", "1"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!(lines[0]["type"], "snapshot");
    assert_eq!(lines[1]["type"], "event");
    assert_eq!(lines[1]["event"]["kind"], "task.created");
    assert_eq!(lines[1]["event"]["eventSeq"], 2);
    assert_eq!(lines[1]["event"]["epochId"], "epoch-a");
    let event_paths: Vec<String> = hub
        .all()
        .into_iter()
        .filter(|request| request.path.starts_with("/v1/events"))
        .map(|request| request.path)
        .collect();
    assert_eq!(event_paths, vec!["/v1/events?after_event=1"]);
}

#[tokio::test]
async fn global_watch_reconnect_resumes_from_the_last_event_seq_without_replays() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (out, err) = ok(&["--json", "watch", "--limit", "3"], &url).await;
    assert_eq!(err, "");
    let lines = json_lines(&out);
    assert_eq!(
        lines.iter().map(|line| &line["type"]).collect::<Vec<_>>(),
        ["snapshot", "event", "event", "snapshot", "event"]
    );
    let seqs: Vec<u64> = lines
        .iter()
        .filter(|line| line["type"] == "event")
        .map(|line| line["event"]["eventSeq"].as_u64().unwrap())
        .collect();
    assert_eq!(seqs, vec![1, 2, 3], "no replayed event is delivered twice");
    let event_paths: Vec<String> = hub
        .all()
        .into_iter()
        .filter(|request| request.path.starts_with("/v1/events"))
        .map(|request| request.path)
        .collect();
    assert_eq!(
        event_paths,
        vec!["/v1/events", "/v1/events?after_event=2&epoch=test-epoch"]
    );
}

#[tokio::test]
async fn attention_watch_resumes_after_event_and_wakes_on_a_replayed_failure() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 50);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 50,
            "payload": {"taskId": failed, "kind": "settle", "status": "failed"},
            "eventSeq": 5,
            "epochId": "epoch-resume",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "4", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "status": "failed"}])
    );
    assert_eq!(decision["eventSeq"], 5);
    assert_eq!(decision["epochId"], "epoch-resume");
    let event_path = hub
        .all()
        .into_iter()
        .find(|request| request.path.starts_with("/v1/events"))
        .expect("attention resume opens the event stream")
        .path;
    assert_eq!(event_path, "/v1/events?after_event=4");
}

#[tokio::test]
async fn global_watch_epoch_round_trips_and_reports_epoch_mismatch() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "epochMismatch",
                "requestedAfterEvent": 4,
                "requestedEpoch": "epoch-old",
                "currentEventSeq": 90,
            },
            "eventSeq": 90,
            "epochId": "epoch-new",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
            "--epoch",
            "epoch-old",
            "--limit",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let lines = json_lines(&out);
    assert_eq!(lines.len(), 2, "{out}");
    assert_eq!(lines[1]["type"], "event");
    assert_eq!(lines[1]["event"]["kind"], "resyncRequired");
    assert_eq!(lines[1]["event"]["payload"]["reason"], "epochMismatch");
    assert_eq!(lines[1]["event"]["eventSeq"], 90);
    assert_eq!(lines[1]["event"]["epochId"], "epoch-new");
    let event_path = hub
        .all()
        .into_iter()
        .find(|request| request.path.starts_with("/v1/events"))
        .expect("global watch opens the event stream")
        .path;
    assert_eq!(event_path, "/v1/events?after_event=4&epoch=epoch-old");
}

#[tokio::test]
async fn settled_and_any_resume_forward_a_full_length_epoch() {
    let epoch = "x".repeat(128);
    for mode in ["settled", "any"] {
        let hub = Hub::default();
        let task = "ABCDEFGHJKMNPQRS";
        set_status(&hub, task, "idle");
        hub.task_settled.lock().unwrap().insert(task.to_owned(), 1);
        set_event_frames(
            &hub,
            vec![json!({
                "kind":"task.lifecycle", "createdAtMs":50,
                "payload":{"taskId":task,"kind":"settle","status":"idle"},
                "eventSeq":5, "epochId":epoch,
            })],
        );
        let url = start(hub.clone()).await;
        let (out, _) = ok(
            &[
                "--json",
                "watch",
                "--after-event",
                "4",
                "--epoch",
                &epoch,
                "--until",
                mode,
                "--timeout",
                "5",
            ],
            &url,
        )
        .await;
        assert_eq!(parse_decision(&out)["epochId"], epoch);
        let expected = format!("/v1/events?after_event=4&epoch={epoch}");
        assert!(hub.all().iter().any(|r| r.path == expected), "{mode}");
    }
}

#[tokio::test]
async fn attention_watch_epoch_mismatch_sets_resync_required_and_new_cursor() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "epochMismatch",
                "requestedAfterEvent": 4,
                "requestedEpoch": "epoch-old",
                "currentEventSeq": 90,
            },
            "eventSeq": 90,
            "epochId": "epoch-new",
        })],
    );
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
            "--epoch",
            "epoch-old",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 90);
    assert_eq!(decision["epochId"], "epoch-new");
    let event_path = hub
        .all()
        .into_iter()
        .find(|request| request.path.starts_with("/v1/events"))
        .expect("attention resume opens the event stream")
        .path;
    assert_eq!(event_path, "/v1/events?after_event=4&epoch=epoch-old");
}

#[tokio::test]
async fn attention_watch_defaults_to_stream_wake_and_confirms_authoritative_chat() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000041";
    let mention = "msg_00000000000000000000000000000042";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, vec![chat_message(baseline, "myrlet", 100, &[])]);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "chat.owner_mentioned",
            "createdAtMs": 300,
            "payload": {
                "eventId": "evt_chat",
                "name": "chat.owner_mentioned",
                "timestamp": "1970-01-01T00:00:00Z",
                "data": {
                    "message_id": mention,
                    "space_id": "myrlet",
                    "task_id": null,
                    "mentions": ["owner"]
                },
                "cursor": null
            },
            "eventSeq": 7,
            "epochId": "epoch-stream",
        })],
    );
    set_event_delay(&hub, Duration::from_millis(250));
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "3",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| chat_reads(&hub, "myrlet") == 0).await;
        tokio::time::sleep(Duration::from_millis(80)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(mention, "myrlet", 300, &["owner"]),
                chat_message(baseline, "myrlet", 100, &[]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["eventSeq"], 7);
    assert_eq!(decision["epochId"], "epoch-stream");
    let event_path = hub
        .all()
        .into_iter()
        .find(|request| request.path.starts_with("/v1/events"))
        .expect("attention attaches the event stream by default")
        .path;
    assert_eq!(event_path, "/v1/events");
}

#[tokio::test]
async fn attention_watch_falls_back_to_polling_when_the_event_stream_is_unavailable() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000051";
    let mention = "msg_00000000000000000000000000000052";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, vec![chat_message(baseline, "myrlet", 100, &[])]);
    hub.scripted_server_errors
        .lock()
        .unwrap()
        .insert("GET /v1/events".to_string(), 1);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "3",
    ];
    let (result, _) = tokio::join!(run(&args, Some(&url), Some("admin-token")), async {
        wait_while(|| chat_reads(&hub, "myrlet") == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(mention, "myrlet", 300, &["owner"]),
                chat_message(baseline, "myrlet", 100, &[]),
            ],
        );
    });
    let (code, out, err) = result;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["resyncRequired"], true);
    assert!(chat_reads(&hub, "myrlet") >= 2);
    assert!(event_requests(&hub) >= 1);
}

#[tokio::test]
async fn attention_watch_keeps_resync_required_from_its_default_event_stream() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "evicted",
                "currentEventSeq": 44,
            },
            "eventSeq": 44,
            "epochId": "epoch-restart",
        })],
    );
    let url = start(hub.clone()).await;
    let (code, out, err) = run(
        &["--json", "watch", "--until", "attention", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 44);
    assert_eq!(decision["epochId"], "epoch-restart");
}

#[tokio::test]
async fn attention_watch_reports_resync_required_and_continues_polling() {
    let hub = Hub::default();
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "resyncRequired",
            "createdAtMs": 70,
            "payload": {
                "resyncRequired": true,
                "reason": "evicted",
                "requestedAfterEvent": 1,
                "currentEventSeq": 90,
            },
            "eventSeq": 90,
            "epochId": "epoch-new",
        })],
    );
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "1",
            "--until",
            "attention",
            "--timeout",
            "1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 90);
    assert_eq!(decision["epochId"], "epoch-new");
}
