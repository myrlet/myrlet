//! Inbox JSON rendering: machine-readable commands avoid display-only metadata reads.

use crate::support::*;

const MESSAGE_ID: &str = "msg_0123456789abcdef0123456789abcdef";
const TASK_ID: &str = "VDEF9MW1430B91M0";

#[tokio::test]
async fn inbox_json_commands_do_not_perform_human_metadata_reads() {
    let hub = Hub::default();
    *hub.inbox_messages.lock().unwrap() = vec![inbox_message(MESSAGE_ID, 100, "note")];
    let url = start(hub.clone()).await;

    let (out, err) = ok(&["--json", "list", "messages"], &url).await;
    assert_eq!(err, "");
    let page: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(page["messages"][0]["id"], MESSAGE_ID);
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path.split('?').next(), Some("/v1/inbox"));

    let target = format!("message:{MESSAGE_ID}");
    let (out, err) = ok(&["--json", "show", &target], &url).await;
    assert_eq!(err, "");
    let shown: Value = serde_json::from_str(&out).unwrap();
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
    assert_eq!(created["taskId"], TASK_ID);
    let requests = hub.all();
    assert_eq!(requests.len(), 3, "{requests:?}");
    assert_eq!(requests[2].method, "POST");
    assert_eq!(requests[2].path, "/v1/inbox");

    let (out, err) = ok(&["--json", "update", &target, "--read"], &url).await;
    assert_eq!(err, "");
    let updated: Value = serde_json::from_str(&out).unwrap();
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
