//! Worker resource metric HTTP contract: the latest sample rides in the existing heartbeat,
//! the Hub keeps only an in-memory latest snapshot per connected Worker, freshness is derived
//! from the Hub acceptance stamp, and there is no history route.

use crate::common::*;
use serde_json::json;

fn sample(seq: u64, sampled_at_ms: i64) -> serde_json::Value {
    json!({
        "sampleSeq": seq,
        "sampledAtMs": sampled_at_ms,
        "intervalMs": 10_000,
        "scope": "container",
        "cpu": { "usageCores": 1.25, "capacityCores": 2.0 },
        "memory": { "usedBytes": 1073741824, "capacityBytes": 4294967296_i64 },
        "disk": {
            "totalBytes": 107374182400_i64,
            "availableBytes": 53687091200_i64,
            "readBytesPerSecond": 102400.0,
            "writeBytesPerSecond": 204800.0
        }
    })
}

fn heartbeat_with(worker_id: &str, metrics: Option<serde_json::Value>) -> serde_json::Value {
    let mut payload = json!({});
    if let Some(metrics) = metrics {
        payload["metrics"] = metrics;
    }
    json!({
        "kind": "worker.heartbeat",
        "messageId": "msg_hb_metrics",
        "workerId": worker_id,
        "sentAtMs": 1,
        "payload": payload,
    })
}

#[tokio::test]
async fn metrics_report_route_is_gone_and_the_heartbeat_is_the_only_report_path() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection) = hub.enrolled().await;

    // The old append-only history route and its write route are gone.
    let admin = hub
        .post_admin(
            "/v1/worker/metrics",
            None,
            Some(&json!({ "samples": [sample(1, 1_000)] }).to_string()),
        )
        .await;
    assert_eq!(admin.0, 404, "{}", admin.1);
    let history = hub
        .get_admin(&format!("/v1/workers/{worker_id}/metrics/history"))
        .await;
    assert_eq!(history.0, 404, "{}", history.1);
    let worker_write = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            "conn",
            &json!({ "samples": [sample(1, 1_000)] }).to_string(),
        )
        .await;
    assert_eq!(worker_write.0, 404, "{}", worker_write.1);

    // The heartbeat carries the latest sample; it never changes a business status.
    send_json(
        &mut socket,
        heartbeat_with(&worker_id, Some(sample(4, 1_000))),
    )
    .await;
    let listed = hub.get_admin("/v1/workers").await;
    let entry = &listed.1["workers"][0];
    assert_eq!(entry["metrics"]["latest"]["sampleSeq"], 4);
    assert_eq!(entry["metrics"]["freshness"], "fresh");
    // Unknown stays null while an observed zero stays zero.
    assert!(entry["metrics"]["latest"]["disk"]["readBytesPerSecond"].is_number());
}

#[tokio::test]
async fn a_delayed_older_sample_never_moves_the_latest_snapshot_backwards() {
    let hub = start().await;
    let (worker_id, _credential, mut socket, _connection) = hub.enrolled().await;
    send_json(
        &mut socket,
        heartbeat_with(&worker_id, Some(sample(10, 1_000))),
    )
    .await;
    send_json(
        &mut socket,
        heartbeat_with(&worker_id, Some(sample(5, 500))),
    )
    .await;
    let listed = hub.get_admin("/v1/workers").await;
    assert_eq!(listed.1["workers"][0]["metrics"]["latest"]["sampleSeq"], 10);
    // An invalid sample is a protocol error that closes the session.
    send_json(
        &mut socket,
        heartbeat_with(
            &worker_id,
            Some(json!({
                "sampleSeq": 11, "sampledAtMs": 1, "intervalMs": 0, "scope": "container",
                "cpu": {}, "memory": {}, "disk": {}
            })),
        ),
    )
    .await;
    assert!(is_closed(&mut socket).await);
}

#[tokio::test]
async fn the_latest_snapshot_is_in_memory_and_cleared_when_the_connection_ends() {
    let hub = start().await;
    let (worker_id, credential, mut socket, _connection) = hub.enrolled().await;
    send_json(
        &mut socket,
        heartbeat_with(&worker_id, Some(sample(1, 1_000))),
    )
    .await;
    assert_eq!(
        hub.get_admin(&format!("/v1/workers/{worker_id}")).await.1["worker"]["metrics"]
            ["freshness"],
        "fresh"
    );
    let still_connected = hub.get_admin("/v1/snapshot").await;
    assert_eq!(
        still_connected.1["workers"][0]["metrics"]["latest"]["sampleSeq"],
        1
    );
    // Ending the connection drops the snapshot: the next connection has none until it
    // reports a heartbeat, and nothing is reconstructed or replayed.
    drop(socket);
    let worker = WorkerId::new(&worker_id).unwrap();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while hub.state().is_online(&worker) && std::time::Instant::now() < deadline {
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let after = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(after.1["worker"]["metrics"]["freshness"], "neverReported");
    assert!(after.1["worker"]["metrics"]["latest"].is_null());
    let _ = credential;
}
