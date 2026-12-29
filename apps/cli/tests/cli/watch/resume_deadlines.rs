//! Resumed waits under slow/stalled sources, permanent stream failures, archives, and coalescing.

use std::time::Duration;

use super::*;

#[tokio::test]
async fn attention_resume_fast_space_releases_hold_and_next_wait_reaches_second_failure() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, first, "failed");
    set_terminal_at_ms(&hub, first, 70);
    set_status(&hub, second, "failed");
    set_terminal_at_ms(&hub, second, 80);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-fast",
            }),
            failed_settlement_frame(first, 70, 7, "epoch-fast"),
            failed_settlement_frame(second, 80, 8, "epoch-fast"),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": first, "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 7,
        "the fast Chat scan completes and releases the held cursor past A"
    );
    assert_eq!(decision["epochId"], "epoch-fast");

    let cursor = decision["eventSeq"].as_u64().unwrap().to_string();
    let decision = resume_decision(&url, cursor.as_str(), "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": second, "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 8,
        "the next wait resumes from the first decision's actual cursor and reaches B"
    );
}

#[tokio::test]
async fn attention_resume_fast_paginated_chat_reaches_second_page_and_reaches_b_on_next_wait() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    let peer_new = "msg_00000000000000000000000000000c01";
    let peer_old = "msg_00000000000000000000000000000c02";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_page_size(&hub, 1);
    set_chat_messages(
        &hub,
        vec![
            chat_message(peer_new, "myrlet", 65, &["dev"]),
            chat_message(peer_old, "myrlet", 55, &["dev"]),
        ],
    );
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, first, "failed");
    set_terminal_at_ms(&hub, first, 70);
    set_status(&hub, second, "failed");
    set_terminal_at_ms(&hub, second, 80);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-pages",
            }),
            failed_settlement_frame(first, 70, 7, "epoch-pages"),
            failed_settlement_frame(second, 80, 8, "epoch-pages"),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": first, "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 7,
        "both fast Chat pages finish before finalizing A"
    );
    assert!(
        chat_reads(&hub, "myrlet") >= 2,
        "the second Chat page must be read before finalizing"
    );

    let cursor = decision["eventSeq"].as_u64().unwrap().to_string();
    let decision = resume_decision(&url, cursor.as_str(), "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": second, "status": "failed"}])
    );
    assert_eq!(decision["eventSeq"], 8);
}

#[tokio::test]
async fn attention_resume_fast_paginated_chat_completes_before_a_second_space_mention_reaches_b() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    let paginated = "alpha";
    let mentioned = "myrlet";
    let peer_new = "msg_00000000000000000000000000000f01";
    let peer_old = "msg_00000000000000000000000000000f02";
    let mention = "msg_00000000000000000000000000000f03";
    set_spaces(
        &hub,
        vec![
            space_value(paginated, "Alpha"),
            space_value(mentioned, "Myrlet"),
        ],
    );
    set_chat_page_size(&hub, 1);
    set_chat_messages(
        &hub,
        vec![
            chat_message(peer_new, paginated, 65, &["dev"]),
            chat_message(peer_old, paginated, 55, &["dev"]),
            chat_message(mention, mentioned, 60, &["owner"]),
        ],
    );
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, first, "failed");
    set_terminal_at_ms(&hub, first, 70);
    set_status(&hub, second, "failed");
    set_terminal_at_ms(&hub, second, 80);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-two-spaces",
            }),
            failed_settlement_frame(first, 70, 7, "epoch-two-spaces"),
            failed_settlement_frame(second, 80, 8, "epoch-two-spaces"),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": first, "status": "failed"}])
    );
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["chatMentions"][0]["spaceId"], mentioned);
    assert_eq!(
        decision["eventSeq"], 7,
        "the paginated Space's continuation completes before the mention and A finalize"
    );
    assert!(
        chat_reads(&hub, paginated) >= 2,
        "the second page of the paginated Space must be read"
    );
    assert!(
        hub.all().iter().any(|request| {
            request
                .path
                .starts_with(&format!("/v1/spaces/{paginated}/messages?"))
                && request.path.contains("before=")
        }),
        "the paginated Space must be followed through its before continuation"
    );

    let cursor = decision["eventSeq"].as_u64().unwrap().to_string();
    let decision = resume_decision(&url, cursor.as_str(), "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": second, "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 8,
        "the next wait resumes from the first decision's actual cursor and reaches B"
    );
}

#[tokio::test]
async fn attention_resume_stalled_chat_page_keeps_held_cursor_and_confirmed_mentions() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    let mention = "msg_00000000000000000000000000000d01";
    let peer = "msg_00000000000000000000000000000d02";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_page_size(&hub, 1);
    set_chat_page_delay(&hub, Duration::from_secs(5));
    set_chat_messages(
        &hub,
        vec![
            chat_message(mention, "myrlet", 65, &["owner"]),
            chat_message(peer, "myrlet", 55, &["dev"]),
        ],
    );
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 70);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-stall-page",
            }),
            failed_settlement_frame(failed, 70, 7, "epoch-stall-page"),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "4").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "status": "failed"}])
    );
    assert_eq!(
        decision["chatMentions"][0]["id"], mention,
        "a mention buffered on the completed first page survives a stalled second page"
    );
    assert_eq!(
        decision["eventSeq"], 5,
        "the genuinely stalled Chat scan keeps the held safe cursor"
    );
}

#[tokio::test]
async fn attention_resume_confirmed_match_is_not_lost_to_deadline_with_delayed_stats() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 70);
    set_stats_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-deadline",
            }),
            failed_settlement_frame(failed, 70, 7, "epoch-deadline"),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "1").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 7,
        "the fast post-arm poll completes and releases the held cursor"
    );
}

#[tokio::test]
async fn attention_resume_confirmed_match_wins_deadline_with_slow_chat_and_delayed_stats() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    let mention = "msg_00000000000000000000000000000e01";
    let peer = "msg_00000000000000000000000000000e02";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_page_size(&hub, 1);
    set_chat_page_delay(&hub, Duration::from_secs(2));
    set_chat_messages(
        &hub,
        vec![
            chat_message(mention, "myrlet", 65, &["owner"]),
            chat_message(peer, "myrlet", 55, &["dev"]),
        ],
    );
    set_inbox_messages(&hub, Vec::new());
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 70);
    set_stats_delay(&hub, Duration::from_millis(200));
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 60,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-deadline-slow",
            }),
            failed_settlement_frame(failed, 70, 7, "epoch-deadline-slow"),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "1").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "status": "failed"}])
    );
    assert_eq!(
        decision["chatMentions"][0]["id"], mention,
        "confirmed mentions from the completed first page are retained at the deadline"
    );
    assert_eq!(
        decision["eventSeq"], 5,
        "an unfinished Chat scan at the deadline returns attention with the held cursor"
    );
}

#[tokio::test]
async fn attention_resume_bounds_a_paginated_inbox_burst_and_keeps_signal_order() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    let ids: Vec<String> = (1..=5)
        .map(|index| format!("msg_0000000000000000000000000000b00{index}"))
        .collect();
    let old = "msg_0000000000000000000000000000b000";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    let mut messages = Vec::new();
    for (index, id) in ids.iter().enumerate().rev() {
        messages.push(inbox_message(id, 100 * (index as i64 + 1), "attention"));
    }
    messages.push(inbox_message(old, 50, "older"));
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 550);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 100,
                "payload": {},
                "eventSeq": 6,
                "epochId": "epoch-burst",
            }),
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 200,
                "payload": {},
                "eventSeq": 7,
                "epochId": "epoch-burst",
            }),
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 300,
                "payload": {},
                "eventSeq": 8,
                "epochId": "epoch-burst",
            }),
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 400,
                "payload": {},
                "eventSeq": 9,
                "epochId": "epoch-burst",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 550,
                "payload": {
                    "taskId": failed,
                    "kind": "settle",
                    "status": "failed",
                    "enteredFailed": true,
                },
                "eventSeq": 10,
                "epochId": "epoch-burst",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    let matched: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        matched,
        ids.iter().rev().map(String::as_str).collect::<Vec<_>>(),
        "the newest-first Inbox view is preserved without duplicates"
    );
    assert_eq!(
        decision["terminal"],
        json!([{"id": failed, "status": "failed"}])
    );
    assert_eq!(
        decision["eventSeq"], 10,
        "covered inbox changes and the later failure advance in sequence"
    );
    assert_eq!(decision["epochId"], "epoch-burst");
    assert!(
        inbox_reads(&hub) <= 9,
        "the burst must reuse one paginated scan instead of rereading for every change: {}",
        inbox_reads(&hub)
    );
}

#[tokio::test]
async fn attention_resume_pauses_at_the_inbox_page_budget_without_losing_older_matches() {
    let hub = Hub::default();
    let mention = "msg_0000000000000000000000000000b101";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_messages(&hub, Vec::new());
    let mut messages: Vec<Value> = (0..10)
        .map(|index| {
            let mut message = inbox_message(
                &format!("msg_{:032x}", 1000 + index),
                110 - index,
                "peer chatter",
            );
            message["readAtMs"] = json!(111);
            message
        })
        .collect();
    messages.push(inbox_message(mention, 60, "attention"));
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 50,
            "payload": {},
            "eventSeq": 6,
            "epochId": "epoch-inbox-budget",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["messages"][0]["id"], mention);
    assert_eq!(decision["eventSeq"], 6);
    assert!(
        inbox_reads(&hub) >= 11,
        "the bounded scan must pause and continue through the last page"
    );
}

#[tokio::test]
async fn attention_resume_pauses_at_the_chat_page_budget_without_retaining_peer_chatter() {
    let hub = Hub::default();
    let mention = "msg_0000000000000000000000000000b201";
    set_spaces(&hub, vec![space_value("myrlet", "Myrlet")]);
    set_chat_page_size(&hub, 1);
    let mut messages: Vec<Value> = (0..10)
        .map(|index| {
            chat_message(
                &format!("msg_{:032x}", 2000 + index),
                "myrlet",
                110 - index,
                &["dev"],
            )
        })
        .collect();
    messages.push(chat_message(mention, "myrlet", 60, &["owner"]));
    set_chat_messages(&hub, messages);
    set_inbox_messages(&hub, Vec::new());
    set_event_frames(
        &hub,
        vec![json!({
            "kind": "inbox.changed",
            "createdAtMs": 50,
            "payload": {},
            "eventSeq": 6,
            "epochId": "epoch-chat-budget",
        })],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "attention", "5").await;
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["eventSeq"], 6);
    assert!(
        chat_reads(&hub, "myrlet") >= 11,
        "the bounded scan must pause and continue through the last page"
    );
}

#[tokio::test]
async fn resumed_watch_surfaces_a_permanent_stream_failure_and_keeps_polling() {
    let hub = Hub::default();
    hub.scripted_server_errors
        .lock()
        .unwrap()
        .insert("GET /v1/events".to_string(), 1);
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "7",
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
    assert_eq!(
        err.trim(),
        "warning: event resume stream is unavailable (HTTP 500); continuing authoritative polling and full reconciliation is required"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["resyncRequired"], true);
    assert_eq!(decision["eventSeq"], 7);
    assert!(
        stats_reads(&hub) >= 1 && inbox_reads(&hub) >= 1,
        "authoritative polling continues after the permanent stream failure"
    );
}

#[tokio::test]
async fn resumed_attention_and_settled_checks_ignore_archived_tasks() {
    let hub = Hub::default();
    let failed = "ABCDEFGHJKMNPQRS";
    let settled = "ABCDEFGHJKMNPQRT";
    set_status(&hub, failed, "failed");
    set_terminal_at_ms(&hub, failed, 50);
    set_archived_at_ms(&hub, failed, 100);
    set_status(&hub, settled, "idle");
    hub.task_settled
        .lock()
        .unwrap()
        .insert(settled.to_string(), 1);
    set_archived_at_ms(&hub, settled, 200);
    let url = start(hub.clone()).await;

    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 50,
            "payload": {
                "taskId": failed,
                "kind": "settle",
                "status": "failed",
                "enteredFailed": true,
            },
            "eventSeq": 5,
            "epochId": "epoch-archived",
        })],
    );
    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "4",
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
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["eventSeq"], 5);
    assert!(task_reads(&hub, failed) >= 1);

    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": settled, "kind": "settle", "status": "idle"},
            "eventSeq": 6,
            "epochId": "epoch-archived",
        })],
    );
    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "5",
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
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["eventSeq"], 6);
    assert!(task_reads(&hub, settled) >= 1);

    set_event_frames(
        &hub,
        vec![json!({
            "kind": "task.lifecycle",
            "createdAtMs": 900,
            "payload": {"taskId": settled, "kind": "settle", "status": "idle"},
            "eventSeq": 7,
            "epochId": "epoch-archived",
        })],
    );
    let (code, out, err) = run(
        &[
            "--json",
            "watch",
            "--after-event",
            "6",
            "--until",
            "any",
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
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["eventSeq"], 7);
    assert!(task_reads(&hub, settled) >= 2);
}

#[tokio::test]
async fn settled_resume_coalesces_consecutive_settlements_and_stops_before_unresolved() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    let blocked = "ABCDEFGHJKMNPQRV";
    for id in [first, second, blocked] {
        set_status(&hub, id, "idle");
        hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    }
    hub.scripted_retryable_errors
        .lock()
        .unwrap()
        .insert(format!("GET /v1/tasks/{blocked}"), 1);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 100,
                "payload": {"taskId": first, "kind": "settle", "status": "idle"},
                "eventSeq": 6,
                "epochId": "epoch-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 200,
                "payload": {"taskId": first, "kind": "settle", "status": "idle"},
                "eventSeq": 7,
                "epochId": "epoch-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 300,
                "payload": {"taskId": second, "kind": "settle", "status": "idle"},
                "eventSeq": 8,
                "epochId": "epoch-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 400,
                "payload": {"taskId": blocked, "kind": "settle", "status": "idle"},
                "eventSeq": 9,
                "epochId": "epoch-coalesce",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "settled", "5").await;
    assert_eq!(decision["outcome"], "round");
    assert_eq!(
        decision["terminal"],
        json!([
            {"id": first, "round": 1},
            {"id": second, "round": 1}
        ]),
        "consecutive settlements are coalesced in order and the repeated Round is deduplicated"
    );
    assert_eq!(
        decision["eventSeq"], 8,
        "the unresolved settlement stays at the front for the next wait"
    );
    assert_eq!(decision["epochId"], "epoch-coalesce");

    let decision = resume_decision(&url, "8", "settled", "5").await;
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{"id": blocked, "round": 1}]));
    assert_eq!(decision["eventSeq"], 9);
}

#[tokio::test]
async fn any_resume_coalesces_settlements_and_stops_before_an_intervening_inbox_change() {
    let hub = Hub::default();
    let first = "ABCDEFGHJKMNPQRS";
    let second = "ABCDEFGHJKMNPQRT";
    let message = "msg_0000000000000000000000000000c001";
    for id in [first, second] {
        set_status(&hub, id, "idle");
        hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
    }
    set_inbox_messages(&hub, vec![inbox_message(message, 500, "new note")]);
    set_event_frames(
        &hub,
        vec![
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 100,
                "payload": {"taskId": first, "kind": "settle", "status": "idle"},
                "eventSeq": 6,
                "epochId": "epoch-any-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 200,
                "payload": {"taskId": first, "kind": "settle", "status": "idle"},
                "eventSeq": 7,
                "epochId": "epoch-any-coalesce",
            }),
            json!({
                "kind": "task.lifecycle",
                "createdAtMs": 300,
                "payload": {"taskId": second, "kind": "settle", "status": "idle"},
                "eventSeq": 8,
                "epochId": "epoch-any-coalesce",
            }),
            json!({
                "kind": "inbox.changed",
                "createdAtMs": 500,
                "payload": {},
                "eventSeq": 9,
                "epochId": "epoch-any-coalesce",
            }),
        ],
    );
    let url = start(hub.clone()).await;

    let decision = resume_decision(&url, "5", "any", "5").await;
    assert_eq!(decision["outcome"], "any");
    assert_eq!(
        decision["terminal"],
        json!([
            {"id": first, "round": 1},
            {"id": second, "round": 1}
        ])
    );
    assert!(
        decision.get("messages").is_none(),
        "the intervening Inbox change is preserved for the next wait: {decision}"
    );
    assert_eq!(decision["eventSeq"], 8);
    assert_eq!(decision["epochId"], "epoch-any-coalesce");

    let decision = resume_decision(&url, "8", "any", "5").await;
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["messages"][0]["id"], message);
    assert_eq!(decision["eventSeq"], 9);
}
