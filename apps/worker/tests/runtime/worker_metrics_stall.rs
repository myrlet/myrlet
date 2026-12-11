//! A stalled metrics-reporting endpoint must not delay Task coordination or heartbeats.
//!
//! Metrics sampling and reporting run on their own task. This scenario holds the first
//! successful `POST /v1/worker/metrics` response after the batch is observed, then proves:
//! fresh heartbeats keep arriving past the lease TTL, cancellation still converges, the
//! acknowledged batch is removed from the durable spool, and later batches are reported and
//! settled normally once the one-shot gate is released.
#![cfg(unix)]

use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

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

/// The sequences currently pending in the durable spool.
fn pending_sequences(spool: &Path) -> Vec<u64> {
    let state: Value =
        serde_json::from_slice(&std::fs::read(spool).expect("spool exists")).expect("spool json");
    state["samples"]
        .as_array()
        .expect("samples array")
        .iter()
        .map(|sample| sample["sampleSeq"].as_u64().expect("sampleSeq"))
        .collect()
}

/// Poll until none of `acknowledged` remains pending; removal only happens after a
/// successful receipt settlement.
async fn settled(spool: &Path, acknowledged: &[u64]) -> bool {
    support::eventually(
        || {
            let pending = pending_sequences(spool);
            acknowledged
                .iter()
                .all(|sequence| !pending.contains(sequence))
        },
        Duration::from_secs(5),
    )
    .await
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stalled_metrics_response_never_delays_cancellation_and_recovers() {
    let gate = Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_metrics_gate(Arc::clone(&gate)).await;
    let running = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 60"]));

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // Heartbeat every 100 ms with a 1 s lease: a paused heartbeat would expire the lease.
    let lease = Duration::from_millis(1_000);
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        u64::try_from(lease.as_millis()).expect("lease ms"),
    ));
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    // The first sample is collected after one 10 s cadence; this flush then holds.
    let held = next_metrics(&mut hub, Duration::from_secs(30)).await;
    assert!(!held.is_empty(), "the first metrics batch is non-empty");

    // The stub sent the report before awaiting the one-shot gate, so the response is now
    // stalled. Count only heartbeats stamped after this instant: frames stamped earlier may
    // have been queued before the stall and do not prove the session stayed alive.
    let stalled_ms = protocol::now_ms();
    let stalled_since = Instant::now();
    let observe_for = lease + Duration::from_millis(500);
    let mut fresh = 0usize;
    let mut fresh_span_ms = 0i64;
    while stalled_since.elapsed() < observe_for {
        let frame = hub.next_frame_within(Duration::from_secs(1)).await;
        assert_eq!(
            frame["kind"], "worker.heartbeat",
            "the metrics stall must not answer with another frame: {frame}"
        );
        if let Some(ms) = frame["sentAtMs"].as_i64().filter(|ms| *ms >= stalled_ms) {
            fresh += 1;
            fresh_span_ms = fresh_span_ms.max(ms - stalled_ms);
        }
    }
    assert!(
        fresh >= 5,
        "fresh heartbeats must continue while the metrics response is blocked, saw {fresh}"
    );
    assert!(
        fresh_span_ms >= i64::try_from(lease.as_millis()).expect("lease ms"),
        "fresh heartbeats must span a whole {lease:?} lease after the metrics stall; \
         last fresh heartbeat was {fresh_span_ms} ms after the stall"
    );

    // Cancellation still converges while the metrics response remains blocked.
    let cancel_started = Instant::now();
    hub.send_frame(hub.cancel_frame(TASK));
    let cancelled = next_frame(&mut hub, "task.cancelled", Duration::from_secs(8)).await;
    assert!(cancel_started.elapsed() < Duration::from_secs(8));
    assert_eq!(cancelled["payload"]["taskId"], TASK);

    // Nothing from the blocked batch was acknowledged yet.
    let spool = running.home.worker_metrics_spool();
    assert_eq!(
        pending_sequences(&spool),
        held,
        "the blocked batch is still pending"
    );

    // Release the one-shot gate: the original batch is acknowledged and removed from the
    // persisted spool.
    gate.notify_one();
    assert!(
        settled(&spool, &held).await,
        "every acknowledged sequence from the blocked batch is settled"
    );

    // Subsequent samples are collected, reported, acknowledged, and settled normally.
    let resumed = next_metrics(&mut hub, Duration::from_secs(30)).await;
    let newest_held = held.iter().copied().max().expect("blocked batch non-empty");
    assert!(
        resumed.iter().all(|sequence| *sequence > newest_held),
        "recovery must report newer samples, not retry the settled batch: {resumed:?}"
    );
    assert!(
        settled(&spool, &resumed).await,
        "the resumed batch is acknowledged and settled, not merely observed"
    );
    let pending = pending_sequences(&spool);
    assert!(
        resumed.iter().all(|sequence| !pending.contains(sequence)),
        "resumed sequences have left the persisted spool: {pending:?}"
    );

    running.stop().await;
}
