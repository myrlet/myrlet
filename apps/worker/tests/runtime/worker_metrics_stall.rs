//! A stalled metrics-reporting endpoint must not delay Task coordination or heartbeats.
//!
//! Metrics sampling and reporting run on their own task. This scenario holds the successful
//! `POST /v1/worker/metrics` response after the batch is observed, then proves that
//! cancellation still converges, heartbeats keep their cadence, the durable spool stays
//! bounded, and reporting resumes once the endpoint answers.
#![cfg(unix)]

use std::sync::Arc;
use std::time::Duration;

use serde_json::Value;

use crate::support::{self, Report};

const TASK: &str = "CDD5NYYMD1MVK3KK";

/// Wait for the Worker's next metrics batch, ignoring other HTTP writes.
async fn next_metrics(hub: &mut support::StubHub, bound: Duration) -> Vec<u64> {
    tokio::time::timeout(bound, async {
        loop {
            if let Report::Metrics { samples } = hub.next_report().await {
                return samples;
            }
        }
    })
    .await
    .expect("the Worker never offered a metrics batch")
}

/// Wait for one Hub-bound frame of `kind`, ignoring heartbeats and other frames.
async fn next_frame(hub: &mut support::StubHub, kind: &str, bound: Duration) -> Value {
    tokio::time::timeout(bound, async {
        loop {
            let frame = hub.next_frame().await;
            if frame["kind"] == kind {
                return frame;
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the Worker never sent {kind}"))
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_metrics_response_never_delays_cancellation_and_recovers() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_metrics_gate(Arc::clone(&gate)).await;
    let running = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 60"]));
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    // The first sample is collected after one 10 s cadence; this flush then holds.
    let held = next_metrics(&mut hub, Duration::from_secs(30)).await;
    assert!(!held.is_empty(), "the first metrics batch is non-empty");

    // Task cancellation still converges while the metrics response is stalled.
    let started = std::time::Instant::now();
    hub.send_frame(hub.cancel_frame(TASK));
    let cancelled = next_frame(&mut hub, "task.cancelled", Duration::from_secs(8)).await;
    assert!(started.elapsed() < Duration::from_secs(8));
    assert_eq!(cancelled["payload"]["taskId"], TASK);

    // Heartbeats keep their own cadence; the session loop is not blocked by the flush.
    let heartbeat = next_frame(&mut hub, "worker.heartbeat", Duration::from_secs(7)).await;
    assert_eq!(heartbeat["kind"], "worker.heartbeat");

    // The bounded spool holds only the in-flight batch while the endpoint is stalled;
    // sampling cannot add to it because the dedicated metrics task is awaiting the response.
    let spool = running.home.worker_metrics_spool();
    let state: Value =
        serde_json::from_slice(&std::fs::read(&spool).expect("spool exists")).expect("spool json");
    let pending = state["samples"].as_array().expect("pending array");
    assert_eq!(
        pending.len(),
        held.len(),
        "a stalled report leaves only its in-flight batch pending: {pending:?}"
    );

    // Releasing the endpoint settles the held sample and sampling resumes.
    gate.notify_one();
    let resumed = next_metrics(&mut hub, Duration::from_secs(30)).await;
    let latest = *resumed.last().expect("a resumed batch is non-empty");
    assert!(
        latest > held[0],
        "sampling resumed with a newer sequence: held {held:?}, resumed {resumed:?}"
    );

    running.stop().await;
}
