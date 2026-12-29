//! Resumed waits: replayed events, cursors, retries, and timeouts.

use std::time::Duration;

use super::*;

#[tokio::test]
async fn settled_watch_resumes_after_event_and_wakes_on_a_replayed_settlement() {
    let hub = Hub::default();
    let id = "ABCDEFGHJKMNPQRS";
    set_status(&hub, id, "idle");
    hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": id, "kind": "settle", "status": "idle"},
            "eventSeq": 8,
            "epochId": "epoch-settled",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "7", "settled", "5").await;
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{"id": id, "round": 1}]));
    assert_eq!(decision["eventSeq"], 8);
    assert_eq!(decision["epochId"], "epoch-settled");
}

#[tokio::test]
async fn any_watch_resumes_after_event_and_wakes_on_a_replayed_inbox_message() {
    let hub = Hub::default();
    let message_id = "msg_00000000000000000000000000000009";
    set_inbox_messages(&hub, vec![inbox_message(message_id, 300, "new note")]);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 300,
            "payload": {},
            "eventSeq": 10,
            "epochId": "epoch-any",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "9", "any", "5").await;
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["messages"][0]["id"], message_id);
    assert_eq!(decision["eventSeq"], 10);
    assert_eq!(decision["epochId"], "epoch-any");
}

#[tokio::test]
async fn attention_watch_resumes_after_event_and_wakes_on_a_replayed_chat_mention() {
    let hub = Hub::default();
    let mention_id = "msg_000000000000000000000000000000aa";
    let baseline_id = "msg_000000000000000000000000000000bb";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(
        &hub,
        vec![
            chat_message(mention_id, "myrlet", 200, &["owner"]),
            chat_message(baseline_id, "myrlet", 100, &["dev"]),
        ],
    );
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 200,
            "payload": {},
            "eventSeq": 6,
            "epochId": "epoch-chat",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention_id);
    assert_eq!(decision["eventSeq"], 6);
    assert_eq!(decision["epochId"], "epoch-chat");
}

#[tokio::test]
async fn attention_resume_does_not_skip_a_second_event_during_a_delayed_check() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    set_status(&hub, first, "failed");
    set_terminal_at_ms(&hub, first, 50);
    set_status(&hub, second, "failed");
    set_terminal_at_ms(&hub, second, 60);
    delay_task_read(&hub, first, Duration::from_millis(400));
    set_event_frames(
        &hub,
        vec![
            failed_settlement_frame(first, 50, 41, "epoch-a"),
            failed_settlement_frame(second, 60, 42, "epoch-a"),
        ],
    );
    let url = start(hub.clone()).await;

    let first_decision = resume_decision(&url, "40", "attention", "5").await;
    assert_eq!(first_decision["outcome"], "attention");
    assert_eq!(
        first_decision["terminal"],
        json!([{"id": first, "status": "failed"}])
    );
    assert_eq!(
        first_decision["eventSeq"], 41,
        "the decision cursor must stop at the confirmed event, not the queued second frame"
    );

    let second_decision = resume_decision(&url, "41", "attention", "5").await;
    assert_eq!(second_decision["outcome"], "attention");
    assert_eq!(
        second_decision["terminal"],
        json!([{"id": second, "status": "failed"}])
    );
    assert_eq!(second_decision["eventSeq"], 42);
}

#[tokio::test]
async fn attention_resume_retries_a_transient_task_read_failure() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 50);
    hub.scripted_retryable_errors
        .lock()
        .unwrap()
        .insert(format!("GET /v1/tasks/{failed}"), 1);
    set_event_frames(
        &hub,
        vec![failed_settlement_frame(failed, 50, 5, "epoch-retry")],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "4", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "status": "failed"}])
    );
    assert_eq!(decision["eventSeq"], 5);
    assert_eq!(
        task_reads(&hub, failed),
        2,
        "a transient 503 retains the candidate and retries"
    );
}

#[tokio::test]
async fn settled_watch_resume_services_events_between_fleet_page_retries() {
    let hub = Hub::default();
    let id = "ABCDEFGHJKMNPQRS";
    set_status(&hub, id, "idle");
    hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(id, "idle", true, 0, 1),
            fleet_task_summary("B1HVFTVC1MGC2PSK", "running", false, 0, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_failures.lock().unwrap() = 100;
    set_event_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": id, "kind": "settle", "status": "idle"},
            "eventSeq": 5,
            "epochId": "epoch-fleet",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "4", "settled", "4").await;
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{"id": id, "round": 1}]));
    assert_eq!(decision["eventSeq"], 5);
    assert!(
        task_list_reads(&hub) >= 2,
        "the fleet scan was retrying a later page"
    );
}

#[tokio::test]
async fn any_watch_resume_enforces_the_inbox_cursor_and_retries_a_failed_page() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000001";
    let boundary = "msg_00000000000000000000000000000002";
    let mid = "msg_00000000000000000000000000000003";
    let newest = "msg_00000000000000000000000000000004";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(newest, 250, "newest"),
            inbox_message(mid, 200, "mid"),
            inbox_message(boundary, 150, "cursor"),
            inbox_message(old, 100, "old"),
        ],
    );
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_inbox_page_failures(&hub, 2);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 50,
            "payload": {},
            "eventSeq": 8,
            "epochId": "epoch-any",
        })],
    );
    let url = start(hub.clone()).await;
    let cursor = format!("150:{boundary}");

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--after",
            cursor.as_str(),
            "--until",
            "any",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let ids: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![newest, mid],
        "the explicit cursor excludes itself and older rows: {decision}"
    );
    assert_eq!(
        decision["inboxCursor"],
        format!("250:{newest}"),
        "a complete scan advances to the newest returned message"
    );
}

#[tokio::test]
async fn any_watch_resume_preserves_the_original_cursor_on_a_partial_page_timeout() {
    let hub = Hub::default();
    let boundary = "msg_00000000000000000000000000000012";
    let newer = "msg_00000000000000000000000000000013";
    let older = "msg_00000000000000000000000000000014";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(newer, 250, "newer"),
            inbox_message(boundary, 150, "cursor"),
            inbox_message(older, 100, "older"),
        ],
    );
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_inbox_page_delay(&hub, Duration::from_secs(3));
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 50,
            "payload": {},
            "eventSeq": 8,
            "epochId": "epoch-partial",
        })],
    );
    let url = start(hub.clone()).await;
    let cursor = format!("150:{boundary}");

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--after",
            cursor.as_str(),
            "--until",
            "any",
            "--timeout",
            "1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any", "{decision}");
    assert_eq!(decision["messages"][0]["id"], newer);
    assert_eq!(
        decision["inboxCursor"], cursor,
        "an incomplete later page keeps the original cursor so unseen rows are retried"
    );
    assert_eq!(
        decision["eventSeq"], 7,
        "the unfinished resume event stays ahead of the decision cursor"
    );
}

#[tokio::test]
async fn attention_watch_resumes_a_failed_task_once_and_ignores_its_later_finish() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 50);
    set_event_frames(
        &hub,
        vec![
            failed_settlement_frame(failed, 50, 10, "epoch-failed"),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 70,
                "payload": {"taskId": failed, "kind": "finish", "status": "failed", "enteredFailed": false},
                "eventSeq": 11,
                "epochId": "epoch-failed",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "9", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["eventSeq"], 10);
    assert_eq!(decision["epochId"], "epoch-failed");

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "10",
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
    assert_eq!(decision["epochId"], "epoch-failed");
    assert_eq!(
        decision["eventSeq"], 11,
        "the later Finish is classified and acknowledged without waking attention"
    );
}

#[tokio::test]
async fn settled_watch_timeout_keeps_resync_required_and_the_event_cursor() {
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
            "epochId": "epoch-settled-new",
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
            "settled",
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
    assert_eq!(decision["epochId"], "epoch-settled-new");
}

#[tokio::test]
async fn settled_watch_resume_retries_a_transient_settlement_read() {
    let hub = Hub::default();
    let id = "ABCDEFGHJKMNPQRS";
    set_status(&hub, id, "idle");
    hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    hub.scripted_retryable_errors
        .lock()
        .unwrap()
        .insert(format!("GET /v1/tasks/{id}"), 1);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": id, "kind": "settle", "status": "idle"},
            "eventSeq": 6,
            "epochId": "epoch-settled-retry",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "settled", "5").await;
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{"id": id, "round": 1}]));
    assert_eq!(decision["eventSeq"], 6);
    assert_eq!(task_reads(&hub, id), 2);
}

#[tokio::test]
async fn attention_resume_retries_a_transient_worker_list_failure() {
    let hub = Hub::default();
    let worker_id = "0000000000000004";
    set_workers(&hub, vec![worker_entry(worker_id, false, "pending")]);
    hub.scripted_retryable_errors
        .lock()
        .unwrap()
        .insert("GET /v1/workers".to_string(), 1);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "worker.paired",
            "createdAtMs": 50,
            "payload": {"workerId": worker_id, "approval": "pending"},
            "eventSeq": 6,
            "epochId": "epoch-worker",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["workers"],
        json!([{"workerId": worker_id, "event": "pending_approval"}])
    );
    assert_eq!(decision["eventSeq"], 6);
    assert!(
        worker_reads(&hub) >= 2,
        "a transient worker-list failure retains the replayed candidate"
    );
}

#[tokio::test]
async fn attention_resume_returns_confirmed_decision_after_one_bounded_poll_with_a_slow_space() {
    let hub = Hub::default();
    let message_id = "msg_0000000000000000000000000000a001";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    set_chat_delay(&hub, Duration::from_millis(1_500));
    set_inbox_messages(&hub, vec![inbox_message(message_id, 200, "choose")]);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 200,
            "payload": {},
            "eventSeq": 6,
            "epochId": "epoch-slow",
        })],
    );
    let url = start(hub.clone()).await;

    let (out, err) = tokio::time::timeout(
        Duration::from_secs(4),
        ok(
            &[
                "--json",
                "watch",
                "--after-event",
                "5",
                "--until",
                "attention",
            ],
            &url,
        ),
    )
    .await
    .expect("the confirmed decision must wake without waiting for the slow Space");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["messages"][0]["id"], message_id);
    assert_eq!(
        decision["eventSeq"], 5,
        "the cursor stays before the unfinished Chat scan"
    );
}

#[tokio::test]
async fn attention_resume_checks_a_later_failure_while_a_slow_space_is_unfinished() {
    let hub = Hub::default();
    let message_id = "msg_0000000000000000000000000000a002";
    let failed = "ABCDEFGHJKMNPQRS";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    set_chat_delay(&hub, Duration::from_millis(1_500));
    set_inbox_messages(&hub, vec![inbox_message(message_id, 200, "choose")]);
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 300);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 200,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-slow-fail",
            }),
            failed_settlement_frame(failed, 300, 7, "epoch-slow-fail"),
        ],
    );
    let url = start(hub.clone()).await;

    let (out, err) = tokio::time::timeout(
        Duration::from_secs(4),
        ok(
            &[
                "--json",
                "watch",
                "--after-event",
                "5",
                "--until",
                "attention",
                "--timeout",
                "5",
            ],
            &url,
        ),
    )
    .await
    .expect("the later failure must be reachable without waiting for the slow Space");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "status": "failed"}])
    );
    assert_eq!(decision["messages"][0]["id"], message_id);
    assert_eq!(
        decision["eventSeq"], 5,
        "the cursor remains before the unfinished Chat work"
    );
}

#[tokio::test]
async fn any_watch_resume_explicit_cursor_scans_messages_older_than_the_first_replayed_hint() {
    let hub = Hub::default();
    let boundary = "msg_00000000000000000000000000000021";
    let older = "msg_00000000000000000000000000000022";
    let newer = "msg_00000000000000000000000000000023";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(newer, 300, "newest"),
            inbox_message(older, 200, "missed-but-newer-than-cursor"),
            inbox_message(boundary, 100, "cursor"),
        ],
    );
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_inbox_page_failures(&hub, 1);
    set_event_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 300,
            "payload": {},
            "eventSeq": 8,
            "epochId": "epoch-skew",
        })],
    );
    let url = start(hub.clone()).await;
    let cursor = format!("100:{boundary}");

    let (out, err) = ok(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
            "--after",
            cursor.as_str(),
            "--until",
            "any",
            "--timeout",
            "5",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let ids: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        vec![newer, older],
        "the explicit cursor boundary includes messages newer than it even when older than the event"
    );
    assert_eq!(decision["inboxCursor"], format!("300:{newer}"));
    assert_eq!(
        decision["eventSeq"], 8,
        "the replayed hint that supplied the scan is acknowledged"
    );
    assert_eq!(decision["epochId"], "epoch-skew");
}

#[tokio::test]
async fn any_watch_resume_partial_replay_omits_an_unsafe_baseline_cursor_and_can_be_retried() {
    let hub = Hub::default();
    let newest = "msg_00000000000000000000000000000031";
    let unseen = "msg_00000000000000000000000000000032";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(newest, 300, "newest"),
            inbox_message(unseen, 200, "unseen"),
        ],
    );
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_inbox_page_delay(&hub, Duration::from_secs(3));
    set_event_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 100,
            "payload": {},
            "eventSeq": 8,
            "epochId": "epoch-partial-replay",
        })],
    );
    let url = start(hub.clone()).await;

    let first = resume_decision(&url, "7", "any", "1").await;
    assert_eq!(first["outcome"], "any");
    assert_eq!(first["messages"][0]["id"], newest);
    assert!(
        first.get("inboxCursor").is_none(),
        "a partial resume replay must not return the ordinary baseline cursor: {first}"
    );
    assert_eq!(
        first["eventSeq"], 7,
        "the unfinished replay event is not acknowledged"
    );

    set_inbox_page_delay(&hub, Duration::from_millis(0));
    let second = resume_decision(&url, "7", "any", "4").await;
    assert_eq!(second["outcome"], "any");
    let ids: Vec<&str> = second["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert!(
        ids.contains(&unseen),
        "the retry must still see the row hidden behind the partial first scan: {second}"
    );
    assert_eq!(second["inboxCursor"], format!("300:{newest}"));
}

#[tokio::test]
async fn settled_watch_delayed_stats_timeout_reports_a_received_resync_warning() {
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
            "epochId": "epoch-resync-stats",
        })],
    );
    set_stats_delay(&hub, Duration::from_secs(3));
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "1",
            "--until",
            "settled",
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
    assert_eq!(decision["epochId"], "epoch-resync-stats");
}
