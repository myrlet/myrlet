//! Space Chat CLI request shape and JSON rendering.

use crate::support::*;

const TASK_ID: &str = "R1DX502S605EFK24";
const MESSAGE_ID: &str = "msg_0123456789abcdef0123456789abcdef";
const MESSAGE_KEYS: &[&str] = &[
    "createdAtMs",
    "deliveries",
    "id",
    "inInbox",
    "markdown",
    "mentions",
    "senderKind",
    "senderWorkerId",
    "spaceId",
    "taskId",
    "visibility",
];

#[tokio::test]
async fn chat_post_and_list_send_the_expected_requests() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (out, err) = ok(
        &[
            "--json",
            "chat",
            "post",
            "--space",
            "general",
            "--from-task",
            TASK_ID,
            "--message",
            "hello @owner",
            "--intent",
            "decision",
            "--choice",
            "go=Go",
            "--idempotency-key",
            "chat-key",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let created: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(
        &created,
        &[
            "createdAtMs",
            "decision",
            "deliveries",
            "id",
            "inInbox",
            "markdown",
            "mentions",
            "senderKind",
            "senderWorkerId",
            "spaceId",
            "taskId",
            "visibility",
        ],
        "chat post",
    );
    assert_json_keys(&created["decision"], &["choices"], "chat post decision");
    assert_json_keys(
        &created["decision"]["choices"][0],
        &["id", "label"],
        "chat post decision choice",
    );
    assert_json_keys(
        &created["deliveries"][0],
        &["outcome", "target"],
        "chat post delivery",
    );
    assert_eq!(created["id"], MESSAGE_ID);
    assert_eq!(created["spaceId"], "general");
    assert_eq!(created["taskId"], TASK_ID);
    assert_eq!(created["markdown"], "hello @owner");
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].method, "POST");
    assert_eq!(requests[0].path, "/v1/spaces/general/messages");
    assert_eq!(requests[0].key.as_deref(), Some("chat-key"));
    assert_eq!(requests[0].body["fromTaskId"], TASK_ID);
    assert_eq!(requests[0].body["markdown"], "hello @owner");
    assert_eq!(
        requests[0].body["decision"]["choices"],
        json!([{"id": "go", "label": "Go"}])
    );

    let (out, err) = ok(
        &[
            "--json", "chat", "list", "--space", "general", "--limit", "10",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let page: Value = serde_json::from_str(&out).unwrap();
    assert_json_keys(&page, &["messages", "nextCursor"], "chat list");
    assert_eq!(page["nextCursor"], Value::Null);
    assert_json_keys(&page["messages"][0], MESSAGE_KEYS, "chat list message");
    assert_eq!(page["messages"][0]["id"], MESSAGE_ID);
    assert_eq!(page["messages"][0]["mentions"], json!(["owner"]));
    assert_eq!(page["messages"][0]["deliveries"][0]["outcome"], "inbox");
    let requests = hub.all();
    assert_eq!(requests.len(), 2, "{requests:?}");
    assert_eq!(requests[1].method, "GET");
    assert_eq!(requests[1].path, "/v1/spaces/general/messages?limit=10");
    assert!(
        requests
            .iter()
            .all(|request| request.path.starts_with("/v1/spaces/general/messages")),
        "chat JSON commands must not fetch Task titles or Worker names: {requests:?}"
    );
}

#[tokio::test]
async fn chat_flags_and_cursor_validation_are_usage_errors() {
    let hub = Hub::default();
    let url = start(hub).await;
    let cases: Vec<Vec<&str>> = vec![
        vec!["chat", "post", "--space", "general"],
        vec!["chat", "post", "--message", "hi"],
        vec![
            "chat",
            "post",
            "--space",
            "general",
            "--message",
            "q",
            "--choice",
            "a=A",
        ],
        vec![
            "chat",
            "post",
            "--space",
            "general",
            "--message",
            "q",
            "--intent",
            "decision",
            "--choice",
            "missing-label",
        ],
        vec![
            "chat",
            "post",
            "--space",
            "general",
            "--message",
            "q",
            "--from-task",
            "bad",
        ],
        vec!["chat", "list", "--space", "general", "--limit", "51"],
        vec![
            "chat",
            "list",
            "--space",
            "general",
            "--before",
            "not-a-cursor",
        ],
    ];
    for argv in cases {
        let (code, out, err) = ok_err(&argv, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{argv:?}: {err}");
        assert!(out.is_empty(), "{argv:?}: {out}");
    }
}
