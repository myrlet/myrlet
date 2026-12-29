//! Worker-clock boundaries, settled baselines, and partial-result preservation.

use std::time::Duration;

use super::*;

#[tokio::test]
async fn targeted_round_wait_keeps_worker_clock_boundary() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // Worker time is far behind the Hub's wall clock; the exact Round wait still observes
    // the Worker-observed end boundary and does not consult a Hub watermark.
    hub.round_ended_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), 1);
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "watch", id, "--round", "1"], &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(task_reads(&hub, id), 1);
    assert_eq!(round_reads(&hub, id), 0);
}

#[tokio::test]
async fn settled_watch_closing_task_settling_during_baseline_scan_wakes() {
    let hub = Hub::default();
    let first = "VDEF9MW1430B91M0";
    let later = "B1HVFTVC1MGC2PSK";
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(first, "running", false, 0, 1),
            fleet_task_summary(later, "closing", false, 0, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_delay.lock().unwrap() = Some(Duration::from_millis(800));
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "settled", "--timeout", "5"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| task_list_reads(&hub) < 2).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.task_settled
            .lock()
            .unwrap()
            .insert(later.to_string(), 1);
        set_round_settled_received(&hub, later, 600);
        let mut tasks = hub.fleet_tasks.lock().unwrap().clone().unwrap();
        for task in &mut tasks {
            if task["id"] == later {
                // A closing Task's settlement does not refresh `updatedAtMs`; only the Hub
                // receipt timestamp records that the new settlement happened after the wait.
                task["rounds"]["settled"] = json!(1);
                task["rounds"]["observed"] = json!(1);
                task["rounds"]["current"] = Value::Null;
                task["rounds"]["settledReceivedAtMs"] = json!(600);
            }
        }
        *hub.fleet_tasks.lock().unwrap() = Some(tasks);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": later, "round": 1 }]));
    assert_eq!(decision["remaining"], json!([]));
}

#[tokio::test]
async fn fleet_settled_wakes_for_new_settlement_with_worker_clock_behind_hub() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // The settlement was accepted by the Hub after the wait began (receipt 600 >= 500),
    // while the Worker clock reported an old end time (100).
    let mut summary = fleet_task_summary(id, "idle", true, 1, 1);
    summary["updatedAtMs"] = json!(600);
    set_fleet_tasks(&hub, vec![summary]);
    set_fleet_settled_received(&hub, id, 600);
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    hub.round_ended_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), 100);
    set_round_settled_received(&hub, id, 600);
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "--until", "settled", "--timeout", "2"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    assert_eq!(decision["remaining"], json!([]));
}

#[tokio::test]
async fn fleet_settled_excludes_historical_round_with_worker_clock_ahead() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    // Round 1 settled before the wait (Hub receipt 300 < watermark 500), and a later
    // Hub-stamped Task update (updatedAtMs 700) moved past the watermark. The Worker clock
    // is ahead (endedAtMs 900), but the historical Hub receipt must keep it excluded.
    let mut summary = fleet_task_summary(id, "running", false, 1, 2);
    summary["updatedAtMs"] = json!(700);
    set_fleet_tasks(&hub, vec![summary]);
    set_fleet_settled_received(&hub, id, 300);
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    hub.round_ended_at_ms
        .lock()
        .unwrap()
        .insert(id.to_string(), 900);
    set_round_settled_received(&hub, id, 300);
    // A later Begin could refresh the Task row, but no new Round settles during this wait.
    hub.open_rounds
        .lock()
        .unwrap()
        .insert(id.to_string(), [2].into_iter().collect());
    let url = start(hub.clone()).await;

    let (code, out, err) = run(
        &["--json", "watch", "--until", "settled", "--timeout", "1"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
}

#[tokio::test]
async fn any_watch_keeps_completed_fleet_scan_while_inbox_paginates() {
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
        "4",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["messages"].as_array().unwrap().len(), 5);
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
    assert_eq!(
        task_list_reads(&hub),
        1,
        "the completed fleet scan must not restart for each Inbox page"
    );
}

#[tokio::test]
async fn settled_watch_retries_transient_round_read_during_baseline() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    let mut summary = fleet_task_summary(id, "starting", false, 1, 1);
    summary["updatedAtMs"] = json!(4000);
    summary["rounds"]["settledReceivedAtMs"] = json!(4000);
    set_fleet_tasks(&hub, vec![summary]);
    *hub.stats_generated_at_ms.lock().unwrap() = Some(3000);
    set_round_settled_received(&hub, id, 4000);
    hub.round_failures.lock().unwrap().insert(id.to_string(), 1);
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "--until", "settled", "--timeout", "2"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": id, "round": 1 }]));
    let reads = hub
        .all()
        .iter()
        .filter(|request| request.path == format!("/v1/tasks/{id}/rounds/1"))
        .count();
    assert_eq!(
        reads, 2,
        "the pending watermark check must re-read the Round"
    );
}

#[tokio::test]
async fn settled_watch_preserves_confirmed_match_when_later_baseline_read_times_out() {
    let hub = Hub::default();
    let first = "VDEF9MW1430B91M0";
    let slow = "B1HVFTVC1MGC2PSK";
    let mut first_summary = fleet_task_summary(first, "idle", true, 1, 1);
    first_summary["updatedAtMs"] = json!(600);
    let mut slow_summary = fleet_task_summary(slow, "idle", true, 1, 1);
    slow_summary["updatedAtMs"] = json!(600);
    set_fleet_tasks(&hub, vec![first_summary, slow_summary]);
    set_fleet_settled_received(&hub, first, 600);
    set_fleet_settled_received(&hub, slow, 600);
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    set_round_settled_received(&hub, first, 600);
    set_round_settled_received(&hub, slow, 600);
    hub.round_delays
        .lock()
        .unwrap()
        .insert(slow.to_string(), Duration::from_secs(5));
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &["--json", "watch", "--until", "settled", "--timeout", "1"],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "round");
    assert_eq!(decision["terminal"], json!([{ "id": first, "round": 1 }]));
}

#[tokio::test]
async fn any_watch_preserves_completed_inbox_result_when_baseline_read_times_out() {
    let hub = Hub::default();
    let id = "VDEF9MW1430B91M0";
    let old_id = "msg_00000000000000000000000000000007";
    let new_id = "msg_00000000000000000000000000000008";
    let mut summary = fleet_task_summary(id, "idle", true, 1, 1);
    summary["updatedAtMs"] = json!(600);
    set_fleet_tasks(&hub, vec![summary]);
    set_fleet_settled_received(&hub, id, 600);
    set_round_settled_received(&hub, id, 600);
    set_inbox_messages(
        &hub,
        vec![
            inbox_message(new_id, 200, "new note"),
            inbox_message(old_id, 100, "old note"),
        ],
    );
    *hub.stats_generated_at_ms.lock().unwrap() = Some(500);
    hub.round_delays
        .lock()
        .unwrap()
        .insert(id.to_string(), Duration::from_secs(5));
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
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["messages"][0]["id"], new_id);
    assert_eq!(decision["inboxCursor"], format!("200:{new_id}"));
}
