//! `myrlet owner brief`: JSON and human rendering over existing Hub read routes.

use crate::support::*;

const TASK_ID: &str = "R1DX502S605EFK24";

fn space_message(
    id: &str,
    space: &str,
    mentions: &[&str],
    created_at_ms: i64,
    markdown: &str,
) -> Value {
    json!({
        "id": id,
        "spaceId": space,
        "senderKind": "task",
        "senderWorkerId": "0000000000000000",
        "taskId": TASK_ID,
        "markdown": markdown,
        "createdAtMs": created_at_ms,
        "mentions": mentions,
        "deliveries": [],
        "inInbox": mentions.contains(&"owner"),
        "visibility": "space",
    })
}

#[tokio::test]
async fn owner_brief_composes_existing_read_routes_in_json_and_human_modes() {
    let hub = Hub::default();
    let mut online = worker_value();
    online["workerId"] = json!("0000000000000000");
    online["online"] = json!(true);
    online["activeTasks"] = json!(1);
    online["name"] = json!("builder");
    let mut offline = worker_value();
    offline["workerId"] = json!("0000000000000001");
    offline["online"] = json!(false);
    offline["activeTasks"] = json!(0);
    offline["name"] = json!("spare");
    offline["inventory"] = Value::Null;

    let mut running = fleet_task_summary(TASK_ID, "running", true, 0, 1);
    running["title"] = json!("Run the build");
    running["spaceId"] = json!("general");
    running["updatedAtMs"] = json!(40);
    let mut queued = fleet_task_summary("VDEF9MW1430B91M0", "queued", false, 0, 0);
    queued["title"] = json!("Queue follow-up");
    queued["spaceId"] = json!("ops");
    queued["updatedAtMs"] = json!(30);
    let mut finished = fleet_task_summary("H0JDJ76PRKWAXKWK", "finished", false, 1, 1);
    finished["spaceId"] = json!("ops");
    *hub.snapshot.lock().unwrap() = Some(json!({
        "generatedAtMs": 100,
        "tasksTruncated": false,
        "totalTasks": 2,
        "workers": [offline, online],
        "tasks": [finished, running, queued],
    }));
    *hub.spaces.lock().unwrap() = Some(vec![
        space_value("general", "General"),
        space_value("ops", "Operations"),
    ]);
    let mut pending = inbox_message(
        "msg_0123456789abcdef0123456789abcdef",
        110,
        "Which build should publish?",
    );
    pending["taskId"] = json!(TASK_ID);
    pending["decision"] = json!({"choices": [{"id": "go", "label": "Go"}]});
    let mut answered = inbox_message(
        "msg_1123456789abcdef0123456789abcdef",
        90,
        "Already answered",
    );
    answered["decision"] = json!({"choices": []});
    answered["withdrawnAtMs"] = json!(95);
    *hub.inbox_messages.lock().unwrap() = vec![pending, answered];
    *hub.chat_messages.lock().unwrap() = Some(vec![
        space_message(
            "msg_2123456789abcdef0123456789abcdef",
            "general",
            &["owner"],
            10,
            "@owner build needs a decision",
        ),
        space_message(
            "msg_3123456789abcdef0123456789abcdef",
            "ops",
            &["admin"],
            20,
            "@admin please review",
        ),
        space_message(
            "msg_4123456789abcdef0123456789abcdef",
            "general",
            &[],
            30,
            "passive note",
        ),
    ]);
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "owner", "brief"], &url).await;
    assert_eq!(err, "");
    let brief: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(brief["generatedAtMs"], 100);
    assert_eq!(brief["tasksTruncated"], false);
    assert_eq!(brief["totalTasks"], 2);
    assert_eq!(
        brief["workers"]["online"][0]["workerId"],
        "0000000000000000"
    );
    assert_eq!(brief["workers"]["online"][0]["slots"], 4);
    assert_eq!(brief["workers"]["online"][0]["activeTasks"], 1);
    assert_eq!(brief["workers"]["online"][0]["availableSlots"], 3);
    assert_eq!(
        brief["workers"]["offline"][0]["workerId"],
        "0000000000000001"
    );
    assert_eq!(brief["workers"]["offline"][0]["slots"], Value::Null);
    assert_eq!(
        brief["workers"]["offline"][0]["availableSlots"],
        Value::Null
    );

    let general = &brief["spaces"][0];
    assert_eq!(general["id"], "general");
    assert_eq!(general["documents"]["memory"]["id"], "space:general:memory");
    assert_eq!(general["documents"]["memory"]["revision"], 2);
    assert_eq!(general["documents"]["memory"]["updatedAtMs"], 20);
    assert_eq!(general["documents"]["board"]["id"], "space:general:board");
    assert_eq!(general["tasks"]["active"][0]["id"], TASK_ID);
    assert_eq!(general["tasks"]["active"][0]["status"], "running");
    let ops = &brief["spaces"][1];
    assert_eq!(ops["tasks"]["queued"][0]["id"], "VDEF9MW1430B91M0");
    assert_eq!(ops["tasks"]["failed"].as_array().unwrap().len(), 0);

    let decisions = brief["pendingInboxDecisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 1);
    assert_eq!(brief["pendingInboxDecisionsTruncated"], false);
    assert!(brief["pendingInboxDecisionsNextCursor"].is_null());
    assert_eq!(decisions[0]["id"], "msg_0123456789abcdef0123456789abcdef");
    assert_eq!(decisions[0]["spaceId"], "general");
    assert_eq!(decisions[0]["choices"][0]["id"], "go");

    let mentions = brief["recentOwnerMentions"].as_array().unwrap();
    assert_eq!(mentions.len(), 2);
    assert_eq!(mentions[0]["createdAtMs"], 20);
    assert_eq!(mentions[0]["mentions"], json!(["admin"]));
    assert_eq!(mentions[1]["createdAtMs"], 10);
    assert_eq!(mentions[1]["mentions"], json!(["owner"]));

    let requests = hub.all();
    assert!(requests.len() >= 8, "{requests:?}");
    assert!(
        requests.iter().all(|request| request.method == "GET"
            && (request.path.starts_with("/v1/snapshot")
                || request.path.starts_with("/v1/spaces")
                || request.path.starts_with("/v1/documents/")
                || request.path.starts_with("/v1/inbox"))),
        "owner brief must reuse existing read routes only: {requests:?}"
    );
    assert!(
        requests
            .iter()
            .all(|request| { request.authorization.as_deref() == Some("Bearer admin-token") }),
        "{requests:?}"
    );
    assert!(requests
        .iter()
        .any(|request| { request.path == "/v1/documents/space:ops:board?metadataOnly=true" }));
    assert!(
        requests
            .iter()
            .filter(|request| request.path.starts_with("/v1/documents/"))
            .all(|request| request.path.contains("metadataOnly=true")),
        "{requests:?}"
    );
    assert!(requests
        .iter()
        .any(|request| request.path == "/v1/spaces/general/messages?limit=50"));
    assert!(requests
        .iter()
        .any(|request| request.path == "/v1/inbox?limit=50"));

    let (human, err) = ok(&["owner", "brief"], &url).await;
    assert_eq!(err, "");
    assert!(human.contains("Workers: 1 online, 1 offline"), "{human}");
    assert!(human.contains("Space: general (General)"), "{human}");
    assert!(
        human.contains("Memory: space:general:memory revision=2 updatedAtMs=20"),
        "{human}"
    );
    assert!(human.contains("PendingInboxDecisions: 1"), "{human}");
    assert!(human.contains("RecentOwnerMentions: 2"), "{human}");
    assert!(human.contains("@owner build needs a decision"), "{human}");
}

#[tokio::test]
async fn owner_brief_bounds_multipage_inbox_history_and_continues_with_cursor() {
    let hub = Hub::default();
    *hub.inbox_page_size.lock().unwrap() = Some(2);
    let messages: Vec<Value> = (0..25)
        .map(|index| {
            let mut message = inbox_message(
                &format!("msg_{:032x}", 1000 + index),
                1000 - index as i64,
                &format!("decision {index}"),
            );
            message["taskId"] = json!(TASK_ID);
            message["decision"] = json!({"choices": [{"id": "go", "label": "Go"}]});
            message
        })
        .collect();
    *hub.inbox_messages.lock().unwrap() = messages;
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "owner", "brief"], &url).await;
    assert_eq!(err, "");
    let brief: Value = serde_json::from_str(&out).unwrap();
    let decisions = brief["pendingInboxDecisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 20);
    assert_eq!(brief["pendingInboxDecisionsTruncated"], true);
    let cursor = brief["pendingInboxDecisionsNextCursor"]
        .as_str()
        .expect("continuation cursor");
    assert_eq!(
        protocol::InboxCursor::decode(cursor).unwrap().id,
        format!("msg_{:032x}", 1019)
    );
    let first_inbox_requests = hub
        .all()
        .iter()
        .filter(|request| request.path.starts_with("/v1/inbox"))
        .count();
    assert_eq!(
        first_inbox_requests, 10,
        "one brief scans at most the bounded ten Inbox pages"
    );

    let (out, err) = ok(
        &["--json", "owner", "brief", "--inbox-cursor", cursor],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let rest: Value = serde_json::from_str(&out).unwrap();
    let decisions = rest["pendingInboxDecisions"].as_array().unwrap();
    assert_eq!(decisions.len(), 5);
    assert_eq!(decisions[0]["id"], format!("msg_{:032x}", 1020));
    assert_eq!(decisions[4]["id"], format!("msg_{:032x}", 1024));
    assert_eq!(rest["pendingInboxDecisionsTruncated"], false);
    assert!(rest["pendingInboxDecisionsNextCursor"].is_null());
    let total_inbox_requests = hub
        .all()
        .iter()
        .filter(|request| request.path.starts_with("/v1/inbox"))
        .count();
    assert_eq!(
        total_inbox_requests, 13,
        "continuation scans only the remaining bounded pages"
    );
}

#[tokio::test]
async fn owner_brief_bounds_multipage_mentions_and_continues_with_cursor() {
    let hub = Hub::default();
    *hub.chat_page_size.lock().unwrap() = Some(2);
    *hub.chat_messages.lock().unwrap() = Some(
        (0..25)
            .map(|index| {
                space_message(
                    &format!("msg_{:032x}", 1000 + index),
                    "general",
                    &["owner"],
                    1000 - index as i64,
                    "@owner bounded mention",
                )
            })
            .collect(),
    );
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "owner", "brief"], &url).await;
    assert_eq!(err, "");
    let first: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(first["recentOwnerMentions"].as_array().unwrap().len(), 20);
    assert_eq!(first["recentOwnerMentionsTruncated"], true);
    let cursor = first["recentOwnerMentionsNextCursor"]
        .as_str()
        .expect("mention continuation cursor")
        .to_owned();
    assert_eq!(
        protocol::OwnerBriefMentionCursor::decode(&cursor)
            .unwrap()
            .before
            .unwrap()
            .id,
        format!("msg_{:032x}", 1019)
    );
    assert!(
        hub.all()
            .iter()
            .filter(|request| request.path.starts_with("/v1/documents/"))
            .all(|request| request.path.ends_with("?metadataOnly=true")),
        "the owner brief must not fetch document bodies"
    );

    let (out, err) = ok(
        &[
            "--json",
            "owner",
            "brief",
            "--mentions-cursor",
            cursor.as_str(),
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let rest: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(rest["recentOwnerMentions"].as_array().unwrap().len(), 5);
    assert_eq!(rest["recentOwnerMentionsTruncated"], false);
    assert!(rest["recentOwnerMentionsNextCursor"].is_null());
    assert_eq!(
        rest["recentOwnerMentions"][0]["id"],
        format!("msg_{:032x}", 1020)
    );
}

#[tokio::test]
async fn owner_brief_grammar_rejects_missing_or_extra_words() {
    let hub = Hub::default();
    let url = start(hub).await;
    for argv in [
        vec!["owner"],
        vec!["owner", "brief", "extra"],
        vec!["owner", "unknown"],
        vec!["owner", "brief", "--inbox-cursor", "not-a-cursor"],
        vec!["owner", "brief", "--mentions-cursor", "not-a-cursor"],
    ] {
        let (code, out, err) = ok_err(&argv, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{argv:?}: {err}");
        assert!(out.is_empty(), "{argv:?}: {out}");
    }
}
