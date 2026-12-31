//! Attention waits across chat mentions, inbox, workers, and failed Tasks.

use std::time::Duration;

use super::*;

#[tokio::test]
async fn attention_watch_wakes_on_admin_space_chat_mention_and_ignores_peer_chatter() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000001";
    let peer = "msg_00000000000000000000000000000002";
    let admin = "msg_00000000000000000000000000000003";
    set_chat_messages(
        &hub,
        vec![chat_message(baseline, "myrlet", 100, &["owner"])],
    );
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "8",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| chat_reads(&hub, "myrlet") == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(peer, "myrlet", 200, &["review-a"]),
                chat_message(baseline, "myrlet", 100, &["owner"]),
            ],
        );
        // A peer Dev/Reviewer handoff in Space Chat must not wake the attention wait.
        tokio::time::sleep(Duration::from_millis(1200)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(admin, "myrlet", 300, &["admin"]),
                chat_message(peer, "myrlet", 200, &["review-a"]),
                chat_message(baseline, "myrlet", 100, &["owner"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert_eq!(decision["chatMentions"][0]["id"], admin);
    assert_eq!(decision["chatMentions"][0]["spaceId"], "myrlet");
    assert_eq!(decision["chatMentions"][0]["mentions"], json!(["admin"]));
}

#[tokio::test]
async fn attention_watch_wakes_on_unread_inbox_message_and_decision_request() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000010";
    let notice = "msg_00000000000000000000000000000011";
    let decision_id = "msg_00000000000000000000000000000012";
    set_inbox_messages(&hub, vec![inbox_message(old, 100, "old note")]);
    let url = start(hub.clone()).await;
    let (result, _) = tokio::join!(ok(MYRLET_ATTENTION_ARGS, &url), async {
        wait_while(|| inbox_reads(&hub) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut decision_message = inbox_message(decision_id, 300, "choose one");
        decision_message["decision"] = json!({"choices":[{"id":"A","label":"Do A"}]});
        set_inbox_messages(
            &hub,
            vec![
                decision_message,
                inbox_message(notice, 200, "new notice"),
                inbox_message(old, 100, "old note"),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    let ids: Vec<&str> = decision["messages"]
        .as_array()
        .unwrap()
        .iter()
        .map(|message| message["id"].as_str().unwrap())
        .collect();
    assert_eq!(ids, vec![decision_id, notice]);
    assert_eq!(decision["inboxCursor"], format!("300:{decision_id}"));
}

#[tokio::test]
async fn attention_watch_wakes_on_worker_offline_and_new_pending_worker() {
    let hub = Hub::default();
    let existing_pending = worker_entry("0000000000000002", false, "pending");
    set_workers(
        &hub,
        vec![
            worker_entry("0000000000000001", true, "approved"),
            existing_pending.clone(),
        ],
    );
    let url = start(hub.clone()).await;
    let (result, _) = tokio::join!(ok(MYRLET_ATTENTION_ARGS, &url), async {
        wait_while(|| worker_reads(&hub) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_workers(
            &hub,
            vec![
                worker_entry("0000000000000001", false, "approved"),
                existing_pending,
                worker_entry("0000000000000003", false, "pending"),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["workers"],
        json!([
            {"workerId":"0000000000000001","event":"offline"},
            {"workerId":"0000000000000003","event":"pending_approval"}
        ])
    );
}

#[tokio::test]
async fn attention_watch_wakes_only_on_a_newly_failed_task() {
    let hub = Hub::default();
    let already = "ABCDEFGHJKMNPQRS";
    let newly = "ABCDEFGHJKMNPQRT";
    set_status(&hub, already, "failed");
    set_terminal_at_ms(&hub, already, 20);
    let mut already_failed = fleet_task_summary(already, "failed", false, 0, 1);
    // A later ownership change can refresh updatedAtMs on a historical failed Task.
    already_failed["updatedAtMs"] = json!(999);
    set_fleet_tasks(
        &hub,
        vec![
            already_failed.clone(),
            fleet_task_summary(newly, "running", false, 0, 1),
        ],
    );
    let url = start(hub.clone()).await;
    let (result, _) = tokio::join!(ok(MYRLET_ATTENTION_ARGS, &url), async {
        wait_while(|| task_list_reads(&hub) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_status(&hub, newly, "failed");
        set_terminal_at_ms(&hub, newly, 200);
        let mut newly_failed = fleet_task_summary(newly, "failed", false, 0, 1);
        newly_failed["updatedAtMs"] = json!(200);
        set_fleet_tasks(&hub, vec![already_failed, newly_failed]);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": newly, "status": "failed"}])
    );
}

#[tokio::test]
async fn attention_watch_ignores_routine_task_transitions_and_peer_chatter_until_timeout() {
    let hub = Hub::default();
    let task = "ABCDEFGHJKMNPQRS";
    set_fleet_tasks(&hub, vec![fleet_task_summary(task, "running", false, 0, 1)]);
    set_chat_messages(
        &hub,
        vec![chat_message(
            "msg_00000000000000000000000000000021",
            "myrlet",
            100,
            &[],
        )],
    );
    set_inbox_messages(
        &hub,
        vec![inbox_message(
            "msg_00000000000000000000000000000022",
            100,
            "old",
        )],
    );
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "2",
    ];
    let (result, _) = tokio::join!(ok_err(&args, &url), async {
        tokio::time::timeout(Duration::from_secs(2), async {
            while task_list_reads(&hub) == 0
                || chat_reads(&hub, "myrlet") == 0
                || inbox_reads(&hub) == 0
                || worker_reads(&hub) == 0
            {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_fleet_tasks(
            &hub,
            vec![
                fleet_task_summary(task, "idle", true, 1, 1),
                fleet_task_summary("ABCDEFGHJKMNPQRT", "finished", false, 1, 1),
            ],
        );
        let mut read_notice = inbox_message("msg_00000000000000000000000000000023", 200, "read");
        read_notice["readAtMs"] = json!(250);
        set_inbox_messages(
            &hub,
            vec![
                read_notice,
                inbox_message("msg_00000000000000000000000000000022", 100, "old"),
            ],
        );
        set_chat_messages(
            &hub,
            vec![
                chat_message(
                    "msg_00000000000000000000000000000024",
                    "myrlet",
                    200,
                    &["review-a"],
                ),
                chat_message("msg_00000000000000000000000000000021", "myrlet", 100, &[]),
            ],
        );
    });
    let (code, out, err) = result;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["remaining"], json!([]));
    assert!(decision.get("messages").is_none(), "{decision}");
    assert!(decision.get("chatMentions").is_none(), "{decision}");
    assert!(decision.get("workers").is_none(), "{decision}");
}

#[tokio::test]
async fn attention_watch_wakes_on_owner_mention_without_a_space_filter() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000031";
    let owner_mention = "msg_00000000000000000000000000000032";
    set_chat_messages(&hub, vec![chat_message(baseline, "general", 100, &["dev"])]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "attention", "--timeout", "5"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| chat_reads(&hub, "general") == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(owner_mention, "general", 200, &["owner"]),
                chat_message(baseline, "general", 100, &["dev"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert!(decision["chatMentions"]
        .as_array()
        .unwrap()
        .iter()
        .all(|mention| mention["id"] != baseline));
    assert_eq!(decision["chatMentions"][0]["id"], owner_mention);
    assert_eq!(decision["chatMentions"][0]["mentions"], json!(["owner"]));
}

#[tokio::test]
async fn attention_watch_preserves_confirmed_chat_mentions_when_a_later_page_fails() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000041";
    let peer = "msg_00000000000000000000000000000042";
    let owner_mention = "msg_00000000000000000000000000000043";
    set_chat_messages(&hub, vec![chat_message(baseline, "myrlet", 100, &["dev"])]);
    set_chat_page_size(&hub, 1);
    set_chat_page_failures(&hub, 100);
    let url = start(hub.clone()).await;
    let (result, _) = tokio::join!(ok(MYRLET_ATTENTION_ARGS, &url), async {
        wait_while(|| chat_reads(&hub, "myrlet") == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(owner_mention, "myrlet", 300, &["owner"]),
                chat_message(peer, "myrlet", 200, &["review-a"]),
                chat_message(baseline, "myrlet", 100, &["dev"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert_eq!(decision["chatMentions"][0]["id"], owner_mention);
}

#[tokio::test]
async fn attention_watch_preserves_confirmed_chat_mentions_when_a_later_page_hits_the_deadline() {
    let hub = Hub::default();
    let baseline = "msg_00000000000000000000000000000051";
    let peer = "msg_00000000000000000000000000000052";
    let owner_mention = "msg_00000000000000000000000000000053";
    set_chat_messages(&hub, vec![chat_message(baseline, "myrlet", 100, &["dev"])]);
    set_chat_page_size(&hub, 1);
    set_chat_page_delay(&hub, Duration::from_secs(5));
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "2",
    ];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| chat_reads(&hub, "myrlet") == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_messages(
            &hub,
            vec![
                chat_message(owner_mention, "myrlet", 300, &["owner"]),
                chat_message(peer, "myrlet", 200, &["review-a"]),
                chat_message(baseline, "myrlet", 100, &["dev"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"].as_array().unwrap().len(), 1);
    assert_eq!(decision["chatMentions"][0]["id"], owner_mention);
}

#[tokio::test]
async fn attention_watch_includes_partial_inbox_attention_when_another_source_matches() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000060";
    let notice = "msg_00000000000000000000000000000061";
    let chat_baseline = "msg_00000000000000000000000000000062";
    let owner_mention = "msg_00000000000000000000000000000063";
    set_inbox_messages(&hub, vec![inbox_message(old, 100, "old")]);
    *hub.inbox_page_size.lock().unwrap() = Some(1);
    set_chat_messages(
        &hub,
        vec![chat_message(chat_baseline, "myrlet", 100, &["dev"])],
    );
    let url = start(hub.clone()).await;
    let (result, _) = tokio::join!(ok(MYRLET_ATTENTION_ARGS, &url), async {
        wait_while(|| inbox_reads(&hub) == 0 || chat_reads(&hub, "myrlet") == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut decision = inbox_message(notice, 300, "new notice");
        decision["decision"] = json!({"choices":[{"id":"A","label":"Do A"}]});
        set_inbox_messages(&hub, vec![decision, inbox_message(old, 100, "old")]);
        set_chat_messages(
            &hub,
            vec![
                chat_message(owner_mention, "myrlet", 200, &["owner"]),
                chat_message(chat_baseline, "myrlet", 100, &["dev"]),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["messages"][0]["id"], notice);
    assert_eq!(decision["inboxCursor"], format!("100:{old}"));
    assert_eq!(decision["chatMentions"][0]["id"], owner_mention);
}

#[tokio::test]
async fn attention_watch_wakes_on_a_failure_during_the_first_multi_page_task_scan() {
    let hub = Hub::default();
    let running = "ABCDEFGHJKMNPQRS";
    let failing = "ABCDEFGHJKMNPQRT";
    set_fleet_tasks(
        &hub,
        vec![
            fleet_task_summary(running, "running", false, 0, 1),
            fleet_task_summary(failing, "running", false, 0, 1),
        ],
    );
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.fleet_page_delay.lock().unwrap() = Some(Duration::from_millis(500));
    let url = start(hub.clone()).await;
    let (result, _) = tokio::join!(ok(MYRLET_ATTENTION_ARGS, &url), async {
        tokio::time::timeout(Duration::from_secs(3), async {
            while task_list_reads(&hub) < 2 {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap();
        tokio::time::sleep(Duration::from_millis(50)).await;
        set_status(&hub, failing, "failed");
        set_terminal_at_ms(&hub, failing, 200);
        let mut failed = fleet_task_summary(failing, "failed", false, 0, 1);
        failed["updatedAtMs"] = json!(200);
        set_fleet_tasks(
            &hub,
            vec![fleet_task_summary(running, "running", false, 0, 1), failed],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": failing, "status": "failed"}])
    );
}

#[tokio::test]
async fn attention_watch_wakes_when_a_revoked_worker_repairs_as_pending() {
    let hub = Hub::default();
    let worker_id = "0000000000000004";
    let mut revoked = worker_entry(worker_id, false, "revoked");
    revoked["revoked"] = json!(true);
    set_workers(
        &hub,
        vec![worker_entry("0000000000000001", true, "approved"), revoked],
    );
    let url = start(hub.clone()).await;
    let (result, _) = tokio::join!(ok(MYRLET_ATTENTION_ARGS, &url), async {
        wait_while(|| worker_reads(&hub) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_workers(
            &hub,
            vec![
                worker_entry("0000000000000001", true, "approved"),
                worker_entry(worker_id, false, "pending"),
            ],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["workers"],
        json!([{"workerId": worker_id, "event": "pending_approval"}])
    );
}

#[tokio::test]
async fn slow_space_chat_polling_does_not_starve_an_inbox_attention_wake() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000070";
    let decision_id = "msg_00000000000000000000000000000071";
    set_spaces(
        &hub,
        (0..17)
            .map(|index| space_value(&format!("space{index:02}"), "Slow Space"))
            .collect(),
    );
    set_chat_messages(&hub, Vec::new());
    set_chat_delay(&hub, Duration::from_millis(1500));
    set_inbox_messages(&hub, vec![inbox_message(old, 100, "old")]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "attention", "--timeout", "3"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| inbox_reads(&hub) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        let mut decision = inbox_message(decision_id, 300, "choose");
        decision["decision"] = json!({"choices":[{"id":"A","label":"Do A"}]});
        set_inbox_messages(&hub, vec![decision, inbox_message(old, 100, "old")]);
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["messages"][0]["id"], decision_id);
}

#[tokio::test]
async fn slow_space_chat_polling_rotates_fairly_across_rounds() {
    let hub = Hub::default();
    let mention = "msg_00000000000000000000000000000081";
    set_spaces(
        &hub,
        (0..17)
            .map(|index| space_value(&format!("space{index:02}"), "Slow Space"))
            .collect(),
    );
    set_chat_messages(&hub, Vec::new());
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "attention", "--timeout", "5"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| (0..17).any(|index| chat_reads(&hub, &format!("space{index:02}")) == 0))
            .await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        set_chat_delay(&hub, Duration::from_millis(400));
        set_chat_messages(
            &hub,
            vec![chat_message(mention, "space16", 200, &["owner"])],
        );
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(decision["chatMentions"][0]["id"], mention);
    assert_eq!(decision["chatMentions"][0]["spaceId"], "space16");
}

#[tokio::test]
async fn attention_watch_verifies_all_failed_candidates_with_slow_detail_reads() {
    let hub = Hub::default();
    let candidates: Vec<String> = (0..17).map(|index| format!("ATNFA{index:011}")).collect();
    let newest = candidates.last().unwrap().clone();
    let mut summaries = Vec::new();
    for (index, id) in candidates.iter().enumerate() {
        set_status(&hub, id, "failed");
        set_terminal_at_ms(&hub, id, if index == 16 { 200 } else { 20 });
        delay_task_read(&hub, id, Duration::from_millis(400));
        let mut summary = fleet_task_summary(id, "failed", false, 0, 1);
        summary["updatedAtMs"] = json!(if index == 16 { 200 } else { 999 });
        summaries.push(summary);
    }
    set_fleet_tasks(&hub, summaries);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "6",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": newest, "status": "failed"}])
    );
    assert_eq!(
        task_reads(&hub, &candidates[0]),
        1,
        "confirmed historical failures are cached instead of re-read every cycle"
    );
}

#[tokio::test]
async fn attention_watch_rotates_pending_failed_candidates_after_budget_timeout() {
    let hub = Hub::default();
    let candidates: Vec<String> = (0..9).map(|index| format!("ATPEND{index:010}")).collect();
    let healthy = candidates.last().unwrap().clone();
    let mut summaries = Vec::new();
    for (index, id) in candidates.iter().enumerate() {
        set_status(&hub, id, "failed");
        set_terminal_at_ms(&hub, id, if index == 8 { 200 } else { 20 });
        delay_task_read(&hub, id, Duration::from_millis(600));
        if index < 8 {
            hub.unavailable_tasks.lock().unwrap().insert(id.clone());
        }
        summaries.push(fleet_task_summary(id, "failed", false, 0, 1));
    }
    set_fleet_tasks(&hub, summaries);
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "7",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": healthy, "status": "failed"}])
    );
}

#[tokio::test]
async fn attention_watch_keeps_verifying_pending_failures_when_fleet_pages_retry() {
    let hub = Hub::default();
    let candidates: Vec<String> = (0..9).map(|index| format!("ATPAGE{index:010}")).collect();
    let newest = candidates.last().unwrap().clone();
    let mut tasks = Vec::new();
    for (index, id) in candidates.iter().enumerate() {
        set_status(&hub, id, "failed");
        set_terminal_at_ms(&hub, id, if index == 8 { 200 } else { 20 });
        delay_task_read(&hub, id, Duration::from_millis(600));
        tasks.push(fleet_task_summary(id, "failed", false, 0, 1));
    }
    tasks.push(fleet_task_summary(
        "ATDXYZ0000000000",
        "running",
        false,
        0,
        1,
    ));
    set_fleet_tasks(&hub, tasks);
    *hub.fleet_page_size.lock().unwrap() = Some(9);
    *hub.fleet_page_failures.lock().unwrap() = 100;
    let url = start(hub.clone()).await;
    let args = [
        "--json",
        "watch",
        "--until",
        "attention",
        "--space",
        "myrlet",
        "--timeout",
        "7",
    ];
    let (out, err) = ok(&args, &url).await;
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "attention");
    assert_eq!(
        decision["terminal"],
        json!([{"id": newest, "status": "failed"}])
    );
}

#[tokio::test]
async fn quiet_attention_timeout_returns_the_known_inbox_baseline() {
    let hub = Hub::default();
    let old = "msg_00000000000000000000000000000022";
    set_inbox_messages(&hub, vec![inbox_message(old, 100, "old")]);
    let url = start(hub).await;
    let (code, out, err) = ok_err(
        &["--json", "watch", "--until", "attention", "--timeout", "1"],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(8), "{err}");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["inboxCursor"], format!("100:{old}"));
}
