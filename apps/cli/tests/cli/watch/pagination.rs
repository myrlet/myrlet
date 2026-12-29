//! Pagination, partial deadlines, and retryable page failures across inbox and fleet scans.

use std::time::{Duration, Instant};

use super::*;

#[tokio::test]
async fn inbox_watch_preserves_confirmed_messages_and_cursor_when_deadline_hits_pagination() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=6).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    *hub.inbox_page_delay.lock().unwrap() = Some(Duration::from_secs(5));
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "1",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "inbox");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(returned, vec![ids[5].as_str(), ids[4].as_str()]);
    assert_eq!(
        decision["inboxCursor"], old_cursor,
        "the cursor must not advance past unscanned pages"
    );

    // Replaying with the retained cursor recovers every newer message; duplicates of the
    // already-confirmed prefix are acceptable, gaps are not.
    *hub.inbox_page_delay.lock().unwrap() = None;
    let replay_args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&replay_args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "inbox");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "the replay after a partial deadline must not skip unscanned messages"
    );
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
}

#[tokio::test]
async fn any_watch_preserves_confirmed_inbox_messages_when_deadline_hits_pagination() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=6).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    *hub.inbox_page_delay.lock().unwrap() = Some(Duration::from_secs(5));
    set_fleet_tasks(&hub, Vec::new());
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "1",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(returned, vec![ids[5].as_str(), ids[4].as_str()]);
    assert_eq!(
        decision["inboxCursor"], old_cursor,
        "the cursor must not advance past unscanned pages"
    );

    *hub.inbox_page_delay.lock().unwrap() = None;
    let replay_args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&replay_args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "the replay after a partial deadline must not skip unscanned messages"
    );
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
}

#[tokio::test]
async fn fleet_watch_returns_a_page_one_match_before_a_slow_later_page_deadline() {
    let hub = Hub::default();
    let matched = "VDEF9MW1430B91M0";
    let slow = "B1HVFTVC1MGC2PSK";
    set_status(&hub, matched, "idle");
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(matched, "idle", true, 0, 1),
            fleet_task_summary(slow, "running", false, 0, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_delay.lock().unwrap() = Some(Duration::from_secs(5));
    let url = start(hub.clone()).await;

    let started = Instant::now();
    let (out, err) = ok(
        &["--json", "watch", "--until", "idle", "--timeout", "2"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "page one must not wait for a delayed later page"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "idle");
    assert_eq!(
        decision["terminal"],
        json!([{ "id": matched, "status": "idle" }])
    );
    assert_eq!(task_list_reads(&hub), 1, "the delayed page is never needed");
}

#[tokio::test]
async fn combined_watch_returns_a_page_one_round_match_before_a_slow_later_page_deadline() {
    let hub = Hub::default();
    let matched = "VDEF9MW1430B91M0";
    let slow = "B1HVFTVC1MGC2PSK";
    let mut matched_summary = fleet_task_summary(matched, "idle", true, 1, 1);
    matched_summary["updatedAtMs"] = json!(600);
    let mut slow_summary = fleet_task_summary(slow, "running", false, 0, 1);
    slow_summary["updatedAtMs"] = json!(600);
    set_fleet_tasks(&hub, vec![matched_summary, slow_summary]);
    set_fleet_settled_received(&hub, matched, 600);
    set_round_settled_received(&hub, matched, 600);
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_delay.lock().unwrap() = Some(Duration::from_secs(5));
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    let url = start(hub.clone()).await;

    let started = Instant::now();
    let (out, err) = ok(
        &["--json", "watch", "--until", "any", "--timeout", "2"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    assert!(
        started.elapsed() < Duration::from_millis(1500),
        "page one must not wait for a delayed later page"
    );
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["terminal"], json!([{ "id": matched, "round": 1 }]));
    assert_eq!(task_list_reads(&hub), 1, "the delayed page is never needed");
}

#[tokio::test]
async fn any_watch_wakes_on_a_new_fleet_round_settlement() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    set_status(&hub, id, "running");
    set_fleet_tasks(&hub, vec![fleet_task_summary(id, "running", false, 0, 1)]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "any", "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| task_list_reads(&hub) == 0 || inbox_reads(&hub) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.task_settled.lock().unwrap().insert(id.to_string(), 1);
        set_fleet_tasks(&hub, vec![fleet_task_summary(id, "idle", true, 1, 1)]);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(decision["remaining"], json!([]));
    assert!(decision.get("messages").is_none(), "{decision}");
}

#[tokio::test]
async fn inbox_watch_retries_a_failed_later_page_without_skipping_messages() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=6).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    *hub.inbox_page_failures.lock().unwrap() = 1;
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "inbox",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "inbox");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "a failed later Inbox page must be retried without losing an earlier page"
    );
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
    assert_eq!(
        inbox_reads(&hub),
        4,
        "one failed later-page attempt must be retried from the saved cursor"
    );
}

#[tokio::test]
async fn fleet_watch_retries_a_failed_later_page_without_skipping_tasks() {
    let hub = Hub::default();
    let first = "VDEF9MW1430B91M0";
    let later = "B1HVFTVC1MGC2PSK";
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(first, "running", false, 0, 1),
            fleet_task_summary(later, "idle", true, 1, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_failures.lock().unwrap() = 1;
    let url = start(hub.clone()).await;
    let (out, err) = ok(&["--json", "watch", "--round", "1", "--timeout", "4"], &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": later, "round": 1 }]));
    assert_eq!(
        task_list_reads(&hub),
        3,
        "one failed later-page attempt must be retried from the saved fleet cursor"
    );
}

#[tokio::test]
async fn any_watch_polls_inbox_while_the_fleet_watermark_is_slow() {
    let hub = Hub::default();
    let old_id = "msg_00000000000000000000000000000009";
    let new_id = "msg_0000000000000000000000000000000a";
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(new_id, 200, "new note"),
            inbox_message(old_id, 100, "old note"),
        ],
    );
    set_fleet_tasks(&hub, Vec::new());
    *hub.stats_delay.lock().unwrap() = Some(Duration::from_secs(5));
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{old_id}");
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "1",
    ];
    let started = Instant::now();
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(
        decision["outcome"], "any",
        "Inbox must still be evaluated while Stats is slow: {decision}"
    );
    assert_eq!(decision["messages"][0]["id"], new_id);
    assert_eq!(decision["inboxCursor"], format!("200:{new_id}"));
    assert!(
        inbox_reads(&hub) >= 1,
        "the Inbox must be polled independently of watermark acquisition"
    );
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "a slow Stats read must not consume the whole deadline before polling Inbox"
    );
}

#[tokio::test]
async fn any_watch_keeps_inbox_pagination_while_stats_retries_back_off() {
    let hub = Hub::default();
    let ids: Vec<String> = (1..=12).map(|n| format!("msg_{n:032x}")).collect();
    let messages: Vec<Value> = ids
        .iter()
        .enumerate()
        .rev()
        .map(|(index, id)| inbox_message(id, 100 * (index as i64 + 1), "note"))
        .collect();
    set_inbox_messages(&hub, messages);
    set_fleet_tasks(&hub, Vec::new());
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    *hub.stats_failures.lock().unwrap() = 100;
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let args = [
        "--json",
        "watch",
        "--until",
        "any",
        "--after",
        old_cursor.as_str(),
        "--timeout",
        "4",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    let returned: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        "the complete Inbox backlog must be returned without cursor gaps"
    );
    assert_eq!(decision["inboxCursor"], format!("1200:{}", ids[11]));
    assert_eq!(inbox_reads(&hub), 12, "each Inbox page is read once");
    assert!(
        stats_reads(&hub) < inbox_reads(&hub),
        "Inbox page progress must not reset the Stats watermark retry schedule: {} Stats reads for {} Inbox reads",
        stats_reads(&hub),
        inbox_reads(&hub)
    );
}
