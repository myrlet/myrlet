//! Inbox cursor waits and combined fleet/inbox wakeups.

use std::time::Duration;

use super::*;

#[tokio::test]
async fn inbox_watch_wakes_only_for_a_message_newer_than_the_cursor() {
    let hub = Hub::default();
    let old_id = "msg_00000000000000000000000000000001";
    let new_id = "msg_00000000000000000000000000000002";
    set_inbox_messages(&hub, vec![inbox_message(old_id, 100, "old note")]);
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{old_id}");

    // An older message does not satisfy a wait after the newest cursor.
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
    let (code, out, err) = run(&args, Some(&url), Some("admin-token")).await;
    assert_eq!(code, ExitCode::from(8u8), "{err}");
    assert_eq!(err, "");
    let decision = parse_decision(&out);
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(decision["inboxCursor"], old_cursor.as_str());
    assert!(decision.get("messages").is_none(), "{out}");

    // A message created after the cursor immediately wakes one decision object.
    hub.inbox_messages
        .lock()
        .unwrap()
        .insert(0, inbox_message(new_id, 200, "new note"));
    let decision = watch_after(&url, "inbox", &old_cursor, "4").await;
    assert_eq!(decision["outcome"], "inbox");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["remaining"], json!([]));
    assert_eq!(
        decision["messages"],
        json!([{
            "id": new_id,
            "senderWorkerId": "0000000000000000",
            "taskId": "VDEF9MW1430B91M0",
            "createdAtMs": 200
        }])
    );
    assert_eq!(decision["inboxCursor"], format!("200:{new_id}"));
    assert_eq!(inbox_reads(&hub), 2);
}

#[tokio::test]
async fn inbox_watch_without_after_waits_for_a_new_message_after_its_baseline() {
    let hub = Hub::default();
    let old_id = "msg_00000000000000000000000000000003";
    let new_id = "msg_00000000000000000000000000000004";
    set_inbox_messages(&hub, vec![inbox_message(old_id, 300, "already here")]);
    let url = start(hub.clone()).await;
    let args = ["--json", "watch", "--until", "inbox", "--timeout", "4"];
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| inbox_reads(&hub) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.inbox_messages
            .lock()
            .unwrap()
            .insert(0, inbox_message(new_id, 400, "new note"));
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "inbox");
    let messages = decision["messages"].as_array().unwrap();
    assert_eq!(messages.len(), 1, "{decision}");
    assert_eq!(messages[0]["id"], new_id);
    assert_eq!(decision["inboxCursor"], format!("400:{new_id}"));
}

#[tokio::test]
async fn inbox_watch_collects_all_new_messages_across_byte_shortened_pages() {
    let hub = Hub::default();
    let ids = seed_inbox(&hub, 6);
    // Simulate a byte-shortened page: only two messages per page despite limit 50.
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    let url = start(hub.clone()).await;
    let old_cursor = format!("100:{}", ids[0]);
    let decision = watch_after(&url, "inbox", &old_cursor, "4").await;
    assert_eq!(decision["outcome"], "inbox");
    let returned = message_ids(&decision);
    assert_eq!(
        returned,
        ids[1..]
            .iter()
            .rev()
            .map(String::as_str)
            .collect::<Vec<_>>()
    );
    assert_eq!(decision["inboxCursor"], format!("600:{}", ids[5]));
    assert_eq!(inbox_reads(&hub), 3);
}

#[tokio::test]
async fn any_watch_wakes_on_a_new_inbox_message_with_the_fleet_unchanged() {
    let hub = Hub::default();
    let old_id = "msg_00000000000000000000000000000005";
    let new_id = "msg_00000000000000000000000000000006";
    set_fleet_tasks(&hub, Vec::new());
    set_inbox_messages(&hub, vec![inbox_message(old_id, 500, "old note")]);
    let url = start(hub.clone()).await;
    let old_cursor = format!("500:{old_id}");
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
    let (result, _) = tokio::join!(ok(&args, &url), async {
        wait_while(|| inbox_reads(&hub) == 0).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
        hub.inbox_messages
            .lock()
            .unwrap()
            .insert(0, inbox_message(new_id, 600, "new note"));
    });
    assert_eq!(result.1, "");
    let decision = parse_decision(&result.0);
    assert_eq!(decision["outcome"], "any");
    assert_eq!(decision["terminal"], json!([]));
    assert_eq!(decision["messages"][0]["id"], new_id);
    assert_eq!(decision["inboxCursor"], format!("600:{new_id}"));
    assert_eq!(decision["remaining"], json!([]));
}
