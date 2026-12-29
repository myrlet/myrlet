//! HTTP ingress concurrency regressions.

use std::time::Duration;

use futures::StreamExt;
use tokio::sync::oneshot;

use crate::common::{self, ADMIN};

#[tokio::test]
async fn slow_authenticated_bodies_do_not_hold_command_permits() {
    let hub = common::start().await;
    let capacity = hub.state().command_permits.available_permits();
    let held = hub
        .state()
        .command_permits
        .clone()
        .try_acquire_many_owned((capacity - 1) as u32)
        .expect("leave one command permit available");
    assert_eq!(hub.state().command_permits.available_permits(), 1);

    let (waiting_tx, waiting_rx) = oneshot::channel();
    let (finish_tx, finish_rx) = oneshot::channel();
    let first = futures::stream::once(async {
        Ok::<_, std::io::Error>(b"{\"title\":\"slow authenticated body\",\"prompt\":".to_vec())
    });
    let rest = futures::stream::once(async move {
        let _ = waiting_tx.send(());
        let _ = finish_rx.await;
        Ok::<_, std::io::Error>(b"\"ok\"}".to_vec())
    });
    let body = reqwest::Body::wrap_stream(first.chain(rest));

    let url = format!("{}/v1/tasks", hub.base);
    let slow = tokio::spawn(async move {
        let response = reqwest::Client::new()
            .post(url)
            .bearer_auth(ADMIN)
            .header("Idempotency-Key", "slow-authenticated-body")
            .body(body)
            .send()
            .await
            .unwrap();
        let status = response.status().as_u16();
        let body = response.json().await.unwrap_or(serde_json::Value::Null);
        (status, body)
    });

    tokio::time::timeout(Duration::from_secs(5), waiting_rx)
        .await
        .expect("the handler reached the remainder of the body")
        .unwrap();
    assert!(
        !slow.is_finished(),
        "the request must remain pending until its body completes"
    );
    assert_eq!(
        hub.state().command_permits.available_permits(),
        1,
        "a slow authenticated body must not take a command permit"
    );

    let (status, body) = hub.get_admin("/v1/spaces").await;
    assert_eq!(
        status, 200,
        "an unrelated command must still use the last permit: {body}"
    );
    assert_eq!(hub.state().command_permits.available_permits(), 1);

    finish_tx.send(()).unwrap();
    let (status, body) = tokio::time::timeout(Duration::from_secs(5), slow)
        .await
        .expect("the slow request completed after its body finished")
        .expect("the slow request task did not panic");
    assert_eq!(status, 201, "{body}");
    assert_eq!(hub.state().command_permits.available_permits(), 1);

    drop(held);
    assert_eq!(hub.state().command_permits.available_permits(), capacity);
}
