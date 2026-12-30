#![allow(unused_imports)]

use crate::common::{self, *};

async fn assert_wss_unauthorized(hub: &Hub, token: &str, context: &str) {
    match hub.connect_with(token).await {
        Ok(_) => panic!("{context}"),
        Err(error) => match *error {
            tokio_tungstenite::tungstenite::Error::Http(response) => assert_eq!(
                response.status().as_u16(),
                401,
                "{context}: the Hub must reject the credential instead of failing to connect"
            ),
            other => panic!("{context}: expected an HTTP 401 WSS rejection, got {other:?}"),
        },
    }
}

#[tokio::test]
async fn a_superseded_connection_cannot_claim() {
    let hub = start().await;
    let (worker_id, credential, _socket, connection) = hub.enrolled().await;
    let definition = json!({ "title": "Connection", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("connection"), Some(&definition))
        .await;
    let task_id = created.1["task"]["id"].as_str().unwrap().to_string();
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();

    // Reconnect: the first connection is superseded and its token is rejected.
    let (_socket, newer) = hub.connect(&worker_id, &credential).await;
    let stale = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    assert_eq!(stale.1["error"], "StaleWrite");
    // A missing token is rejected the same way.
    let missing = hub
        .request(
            "POST",
            "/v1/worker/claim",
            Some(&credential),
            None,
            Some(&claim),
        )
        .await;
    assert_eq!(missing.0, 409, "{}", missing.1);
    assert_eq!(missing.1["error"], "StaleWrite");
    let claimed = hub
        .post_worker("/v1/worker/claim", &credential, &newer, &claim)
        .await;
    assert_eq!(claimed.0, 200, "{}", claimed.1);
}

#[tokio::test]
async fn rotation_and_revocation_fence_the_live_worker_session() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection) = hub.enrolled().await;

    let path = format!("/v1/workers/{worker_id}/rotate");
    let rotated = hub.post_admin(&path, None, None).await;
    assert_eq!(rotated.0, 200, "{}", rotated.1);
    let rotated_credential = rotated.1["credential"].as_str().unwrap().to_string();
    assert_ne!(rotated_credential, credential);
    assert!(is_closed(&mut socket).await);
    assert_wss_unauthorized(
        &hub,
        &credential,
        "a rotated credential must not open a WSS session",
    )
    .await;

    let (mut socket, _) = hub.connect(&worker_id, &rotated_credential).await;
    let path = format!("/v1/workers/{worker_id}/revoke");
    assert_eq!(hub.post_admin(&path, None, None).await.0, 204);
    assert!(is_closed(&mut socket).await);
    assert_wss_unauthorized(
        &hub,
        &rotated_credential,
        "a revoked credential must not open a WSS session",
    )
    .await;
    assert_eq!(
        hub.get_as("/v1/tasks", &rotated_credential).await.0,
        401,
        "revocation also fences ordinary HTTP reads immediately"
    );

    let listed = hub.get_admin("/v1/workers").await;
    assert_eq!(listed.1["workers"][0]["revoked"], true);
    assert_eq!(listed.1["workers"][0]["online"], false);
}

#[tokio::test]
async fn same_worker_recovers_claim_after_reconnect() {
    let hub = start().await;
    let (worker, cred, mut socket, connection) = hub.enrolled().await;
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("lost"),
            Some(r#"{"title":"test","prompt":"test"}"#),
        )
        .await;
    let id = task.1["task"]["id"].as_str().unwrap().to_string();
    assert_eq!(read_frame(&mut socket).await["kind"], "hub.wakeup");
    let claim = json!({ "taskId": id, "slotId": "slot-1" }).to_string();
    // The test transport discards the first response; the simulated Worker never learns it.
    assert_eq!(
        hub.post_worker("/v1/worker/claim", &cred, &connection, &claim)
            .await
            .0,
        200
    );
    let committed = hub.get_admin(&format!("/v1/tasks/{id}")).await.1["task"].clone();
    assert_eq!(committed["status"], "starting");
    let (_socket, newer) = hub.connect(&worker, &cred).await;
    let (code, replay) = hub
        .post_worker("/v1/worker/claim", &cred, &newer, &claim)
        .await;
    assert_eq!(code, 200, "replay returned {replay}");
    assert_eq!(replay["taskId"], committed["id"]);
    // A replay is matched on Task and Slot only, so it still returns the committed claim
    // rather than committing a second one with another Executor kind.
    let other_kind =
        json!({ "taskId": id, "slotId": "slot-1", "executorKind": "codex" }).to_string();
    let replayed = hub
        .post_worker("/v1/worker/claim", &cred, &newer, &other_kind)
        .await;
    assert_eq!(replayed.0, 200, "{}", replayed.1);
    assert_eq!(replayed.1["executorKind"], "claude");
}

/// A pending-cancel Store read that fails must close the session instead of admitting it
/// into the lease loop with cancellations undelivered.
#[tokio::test]
async fn a_replay_store_failure_closes_the_session() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    hub.state
        .as_ref()
        .expect("the test Hub state")
        .store
        .execute_test_sql("ALTER TABLE tasks RENAME TO tasks_unavailable".to_string())
        .await
        .expect("break the replay read");

    let (mut socket, _) = hub
        .connect_with_retained(&worker_id, &credential, vec!["ABCDEFGHJKMNPQRS".to_owned()])
        .await;

    assert!(
        is_closed(&mut socket).await,
        "a failed cancel replay must close the session, not enter the lease loop"
    );
    let worker = WorkerId::new(worker_id.clone()).unwrap();
    let state = hub.state.as_ref().expect("the test Hub state");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while state.is_online(&worker) {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a session whose replay failed stayed online"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        state.current_connection(&worker).is_none(),
        "the failed session must not remain the Worker's current connection"
    );
}
