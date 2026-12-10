//! Worker resource metric HTTP contract: connection fencing, idempotent retries, bounded
//! history reads, and latest/freshness projections that never call the Worker.

#![allow(unused_imports)]

use crate::common::{self, *};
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

fn body(samples: Vec<serde_json::Value>) -> String {
    json!({ "samples": samples }).to_string()
}

#[tokio::test]
async fn metrics_writes_require_the_worker_credential_and_current_connection() {
    let hub = start().await;
    let (worker_id, credential, _socket, connection) = hub.enrolled().await;

    // The Admin principal is not accepted on Worker reporting routes.
    let admin = hub
        .post_admin(
            "/v1/worker/metrics",
            None,
            Some(&body(vec![sample(1, 1_000)])),
        )
        .await;
    assert!(
        admin.0 == 401 || admin.0 == 403,
        "Admin is not a Worker principal: {}",
        admin.1
    );

    // A superseded or fabricated connection token is fenced before the body mutates state.
    let stale = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            "conn_not_current",
            &body(vec![sample(1, 1_000)]),
        )
        .await;
    assert_eq!(stale.0, 409, "{}", stale.1);
    assert_eq!(stale.1["error"], "StaleWrite");

    let accepted = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            &connection,
            &body(vec![sample(1, 1_000)]),
        )
        .await;
    assert_eq!(accepted.0, 200, "{}", accepted.1);
    assert_eq!(accepted.1["accepted"], 1);
    assert_eq!(accepted.1["duplicates"], 0);
    assert_eq!(accepted.1["latestSampleSeq"], 1);
    assert!(accepted.1["conflicts"].as_array().unwrap().is_empty());

    // A replacement connection supersedes the old token.
    let (_new_socket, new_connection) = hub.connect(&worker_id, &credential).await;
    let superseded = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            &connection,
            &body(vec![sample(2, 2_000)]),
        )
        .await;
    assert_eq!(superseded.0, 409, "{}", superseded.1);
    let accepted = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            &new_connection,
            &body(vec![sample(2, 2_000)]),
        )
        .await;
    assert_eq!(accepted.0, 200, "{}", accepted.1);
}

#[tokio::test]
async fn identical_retries_are_idempotent_and_conflicts_are_reported() {
    let hub = start().await;
    let (_worker_id, credential, _socket, connection) = hub.enrolled().await;
    let first = vec![sample(1, 1_000), sample(2, 2_000)];
    let accepted = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            &connection,
            &body(first.clone()),
        )
        .await;
    assert_eq!(accepted.0, 200, "{}", accepted.1);
    assert_eq!(accepted.1["accepted"], 2);

    let replay = hub
        .post_worker("/v1/worker/metrics", &credential, &connection, &body(first))
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1["accepted"], 0);
    assert_eq!(replay.1["duplicates"], 2);

    let mut conflicting = sample(2, 2_000);
    conflicting["cpu"]["usageCores"] = json!(99.0);
    let conflict = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            &connection,
            &body(vec![sample(3, 3_000), conflicting]),
        )
        .await;
    assert_eq!(conflict.0, 200, "{}", conflict.1);
    assert_eq!(conflict.1["accepted"], 1);
    assert_eq!(conflict.1["conflicts"], json!([2]));

    let invalid = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            &connection,
            &body(Vec::new()),
        )
        .await;
    assert_eq!(invalid.0, 400, "{}", invalid.1);
}

#[tokio::test]
async fn history_reads_are_bounded_paginated_and_served_while_the_worker_is_offline() {
    let hub = start().await;
    let (worker_id, credential, socket, connection) = hub.enrolled().await;
    let samples = (1..=4).map(|seq| sample(seq, 1_000 + seq as i64)).collect();
    let accepted = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            &connection,
            &body(samples),
        )
        .await;
    assert_eq!(accepted.0, 200, "{}", accepted.1);

    // Drop the Worker connection: the Hub still serves every read locally.
    drop(socket);

    let first = hub
        .get_admin(&format!(
            "/v1/workers/{worker_id}/metrics/history?fromMs=0&toMs=10000&limit=2"
        ))
        .await;
    assert_eq!(first.0, 200, "{}", first.1);
    assert_eq!(first.1["samples"].as_array().unwrap().len(), 2);
    assert_eq!(first.1["samples"][0]["sampleSeq"], 1);
    assert!(first.1["samples"][0]["acceptedAtMs"].is_i64());
    assert_eq!(first.1["nextAfterSeq"], 2);

    let second = hub
        .get_admin(&format!(
            "/v1/workers/{worker_id}/metrics/history?fromMs=0&toMs=10000&limit=2&afterSeq=2"
        ))
        .await;
    assert_eq!(second.0, 200, "{}", second.1);
    assert_eq!(second.1["samples"][0]["sampleSeq"], 3);
    assert_eq!(second.1["nextAfterSeq"], serde_json::Value::Null);

    for bad in [
        "?fromMs=10&toMs=1",
        "?fromMs=0&toMs=10&limit=0",
        "?fromMs=0&toMs=10&limit=1001",
        "?fromMs=0&toMs=10&unknown=1",
        "?fromMs=-1",
        "?fromMs=0&toMs=99999999999999",
    ] {
        let response = hub
            .get_admin(&format!("/v1/workers/{worker_id}/metrics/history{bad}"))
            .await;
        assert_eq!(response.0, 400, "{bad}: {}", response.1);
    }

    // The history route is Owner/Admin only; a Worker credential is refused.
    let worker_read = hub
        .request(
            "GET",
            &format!("/v1/workers/{worker_id}/metrics/history"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(worker_read.0, 403, "{}", worker_read.1);

    let unknown = hub
        .get_admin("/v1/workers/9999999999990000/metrics/history")
        .await;
    assert_eq!(unknown.0, 404, "{}", unknown.1);
}

#[tokio::test]
async fn snapshot_and_worker_detail_expose_only_the_latest_sample_and_freshness() {
    let hub = start().await;
    let (worker_id, credential, _socket, connection) = hub.enrolled().await;
    let accepted = hub
        .post_worker(
            "/v1/worker/metrics",
            &credential,
            &connection,
            &body(vec![sample(1, 1_000), sample(7, 7_000), sample(3, 3_000)]),
        )
        .await;
    assert_eq!(accepted.0, 200, "{}", accepted.1);

    let snapshot = hub.get_admin("/v1/snapshot").await;
    assert_eq!(snapshot.0, 200, "{}", snapshot.1);
    let worker = snapshot.1["workers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|worker| worker["workerId"] == worker_id)
        .expect("the Worker is projected");
    assert_eq!(worker["metrics"]["latest"]["sampleSeq"], 7);
    assert_eq!(worker["metrics"]["latest"]["scope"], "container");
    assert_eq!(worker["metrics"]["freshness"], "fresh");
    assert!(
        worker["metrics"]["samples"].is_null(),
        "the Snapshot never embeds history"
    );

    let detail = hub.get_admin(&format!("/v1/workers/{worker_id}")).await;
    assert_eq!(detail.0, 200, "{}", detail.1);
    assert_eq!(detail.1["worker"]["metrics"]["latest"]["sampleSeq"], 7);
    assert_eq!(detail.1["worker"]["metrics"]["freshness"], "fresh");
}
