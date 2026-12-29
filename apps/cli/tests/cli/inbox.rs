//! Inbox JSON rendering: machine-readable commands avoid display-only metadata reads.

use crate::support::*;

const MESSAGE_ID: &str = "msg_0123456789abcdef0123456789abcdef";
const TASK_ID: &str = "VDEF9MW1430B91M0";
const MESSAGE_KEYS: &[&str] = &[
    "createdAtMs",
    "id",
    "markdown",
    "readAtMs",
    "senderWorkerId",
    "taskId",
];

#[tokio::test]
async fn inbox_json_commands_do_not_perform_human_metadata_reads() {
    let hub = Hub::default();
    *hub.inbox_messages.lock().unwrap() = vec![inbox_message(MESSAGE_ID, 100, "note")];
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "list", "messages"], &url).await;
    assert_eq!(err, "");
    let page: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(&page, &["messages", "nextCursor"], "list messages");
    assert_eq!(page["nextCursor"], Value::Null);
    assert_json_keys(&page["messages"][0], MESSAGE_KEYS, "list messages message");
    assert_eq!(page["messages"][0]["id"], MESSAGE_ID);
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path.split('?').next(), Some("/v1/inbox"));

    let target = format!("message:{MESSAGE_ID}");
    let (out, err) = ok(&["--json", "show", &target], &url).await;
    assert_eq!(err, "");
    let shown: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(&shown, MESSAGE_KEYS, "show message");
    assert_eq!(shown["id"], MESSAGE_ID);
    let requests = hub.all();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[1].method, "GET");
    assert_eq!(requests[1].path, format!("/v1/inbox/{MESSAGE_ID}"));

    let (out, err) = ok(
        &[
            "--json",
            "create",
            "message",
            "--task-id",
            TASK_ID,
            "--message",
            "note",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let created: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(&created, MESSAGE_KEYS, "create message");
    assert_eq!(created["taskId"], TASK_ID);
    let requests = hub.all();
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert_eq!(requests[2].method, "POST");
    assert_eq!(requests[2].path, "/v1/inbox");

    let (out, err) = ok(&["--json", "update", &target, "--read"], &url).await;
    assert_eq!(err, "");
    let updated: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(&updated, MESSAGE_KEYS, "update message read");
    assert_eq!(updated["readAtMs"], 400);
    let requests = hub.all();
    assert_eq!(requests.len(), 4, "{requests:?}");
    assert_eq!(requests[3].method, "PATCH");
    assert_eq!(requests[3].path, format!("/v1/inbox/{MESSAGE_ID}"));

    assert!(
        requests
            .iter()
            .all(|request| request.path.starts_with("/v1/inbox")),
        "JSON Inbox commands must not fetch Task titles or Worker names: {requests:?}"
    );
}

#[tokio::test]
async fn decision_answer_withdraw_and_summary_commands_send_expected_requests() {
    let hub = Hub::default();
    *hub.inbox_summary.lock().unwrap() = vec![json!({
        "taskId": TASK_ID,
        "pendingDecisionCount": 1,
        "unreadNoticeCount": 2,
    })];
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "create",
            "message",
            "--task-id",
            TASK_ID,
            "--message",
            "Which build?",
            "--intent",
            "decision",
            "--choice",
            "publish=Publish now",
            "--choice",
            "wait=Wait until tomorrow",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let created: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(&created, MESSAGE_KEYS, "create message decision");
    let requests = hub.all();
    assert_eq!(requests.last().unwrap().method, "POST");
    assert_eq!(requests.last().unwrap().path, "/v1/inbox");
    assert_eq!(
        requests.last().unwrap().body["decision"]["choices"],
        json!([
            {"id": "publish", "label": "Publish now"},
            {"id": "wait", "label": "Wait until tomorrow"}
        ])
    );

    let target = format!("message:{MESSAGE_ID}");
    let (out, err) = ok(
        &[
            "--json",
            "answer",
            &target,
            "--choice-id",
            "publish",
            "--idempotency-key",
            "answer-choice",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let answered: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(
        &answered,
        &[
            "answer",
            "createdAtMs",
            "decision",
            "id",
            "markdown",
            "readAtMs",
            "senderWorkerId",
            "taskId",
        ],
        "answer message choice",
    );
    assert_json_keys(
        &answered["answer"],
        &["answeredAtMs", "answeredBy", "appendResult", "choiceId"],
        "answer message choice answer",
    );
    assert_json_keys(
        &answered["answer"]["answeredBy"],
        &["kind"],
        "answer message choice answeredBy",
    );
    assert_json_keys(
        &answered["answer"]["appendResult"],
        &["operation", "outcome", "requestId", "startsRound", "taskId"],
        "answer message choice appendResult",
    );
    assert_eq!(answered["answer"]["choiceId"], "publish");
    let requests = hub.all();
    let request = requests.last().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, format!("/v1/inbox/{MESSAGE_ID}/answer"));
    assert_eq!(request.key.as_deref(), Some("answer-choice"));
    assert_eq!(request.body, json!({"choiceId": "publish"}));

    let (out, err) = ok(
        &[
            "--json",
            "answer",
            &target,
            "--text",
            "Send it to staging first",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let answered: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(
        &answered["answer"],
        &["answeredAtMs", "answeredBy", "appendResult", "text"],
        "answer message text answer",
    );
    assert_eq!(answered["answer"]["text"], "Send it to staging first");
    let requests = hub.all();
    let request = requests.last().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, format!("/v1/inbox/{MESSAGE_ID}/answer"));
    assert_eq!(request.body, json!({"text": "Send it to staging first"}));
    assert!(request.key.as_deref().is_some());

    let (out, err) = ok(
        &[
            "--json",
            "update",
            &target,
            "--withdraw",
            "--idempotency-key",
            "withdraw-1",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let withdrawn: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(
        &withdrawn,
        &[
            "createdAtMs",
            "id",
            "markdown",
            "readAtMs",
            "senderWorkerId",
            "taskId",
            "withdrawnAtMs",
        ],
        "update message withdraw",
    );
    assert_eq!(withdrawn["withdrawnAtMs"], 500);
    let requests = hub.all();
    let request = requests.last().unwrap();
    assert_eq!(request.method, "PATCH");
    assert_eq!(request.path, format!("/v1/inbox/{MESSAGE_ID}"));
    assert_eq!(request.key.as_deref(), Some("withdraw-1"));
    assert_eq!(request.body, json!({"withdraw": true}));

    let (out, err) = ok(
        &[
            "--json",
            "list",
            "messages",
            "--summary",
            "--limit",
            "10",
            "--cursor",
            TASK_ID,
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let summary: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(&summary, &["nextCursor", "tasks"], "inbox summary");
    assert_eq!(summary["nextCursor"], Value::Null);
    assert_json_keys(
        &summary["tasks"][0],
        &["pendingDecisionCount", "taskId", "unreadNoticeCount"],
        "inbox summary task",
    );
    assert_eq!(summary["tasks"][0]["taskId"], TASK_ID);
    assert_eq!(summary["tasks"][0]["pendingDecisionCount"], 1);
    assert_eq!(summary["tasks"][0]["unreadNoticeCount"], 2);
    let requests = hub.all();
    let request = requests.last().unwrap();
    assert_eq!(request.method, "GET");
    assert_eq!(
        request.path,
        format!("/v1/inbox/summary?limit=10&cursor={TASK_ID}")
    );
    assert!(
        requests
            .iter()
            .all(|request| request.path.starts_with("/v1/inbox")),
        "JSON Inbox commands must not fetch Task titles or Worker names: {requests:?}"
    );
}

#[tokio::test]
async fn inbox_decision_flags_and_edit_modes_are_usage_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let message = format!("message:{MESSAGE_ID}");
    let cases: Vec<Vec<String>> = vec![
        vec![
            "create".into(),
            "message".into(),
            "--task-id".into(),
            TASK_ID.into(),
            "--message".into(),
            "q".into(),
            "--choice".into(),
            "a=A".into(),
        ],
        vec![
            "create".into(),
            "message".into(),
            "--task-id".into(),
            TASK_ID.into(),
            "--message".into(),
            "q".into(),
            "--intent".into(),
            "notice".into(),
            "--choice".into(),
            "a=A".into(),
        ],
        vec![
            "create".into(),
            "message".into(),
            "--task-id".into(),
            TASK_ID.into(),
            "--message".into(),
            "q".into(),
            "--intent".into(),
            "decision".into(),
            "--choice".into(),
            "missing-label".into(),
        ],
        vec!["answer".into(), message.clone()],
        vec![
            "answer".into(),
            message.clone(),
            "--choice-id".into(),
            "publish".into(),
            "--text".into(),
            "x".into(),
        ],
        vec!["answer".into(), TASK_ID.into(), "--text".into(), "x".into()],
        vec![
            "update".into(),
            message.clone(),
            "--withdraw".into(),
            "--read".into(),
        ],
        vec![
            "update".into(),
            message,
            "--withdraw".into(),
            "--unread".into(),
        ],
    ];
    for args in cases {
        let argv: Vec<&str> = args.iter().map(String::as_str).collect();
        let (code, _, err) = ok_err(&argv, &url).await;
        assert_eq!(code, ExitCode::from(2), "{args:?}: {err}");
    }
    assert!(
        hub.all().is_empty(),
        "usage errors must not contact the Hub"
    );
}
