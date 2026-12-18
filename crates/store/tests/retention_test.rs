//! Expire bookkeeping without disturbing live state.

use protocol::{PairWorkerRequest, WorkerId};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::definition;
use common::T0;

fn artifacts_root() -> std::path::PathBuf {
    std::path::PathBuf::from("/nonexistent-myrlet-artifacts")
}

/// Expired and consumed pairing codes are pruned; a live unredeemed code survives.
#[tokio::test]
async fn expired_and_consumed_pairing_codes_are_pruned() {
    let store = HubStore::open_in_memory().unwrap();
    // One code expires immediately, one is redeemed, one stays live.
    store
        .create_enrollment_code(Some(1), None, T0)
        .await
        .unwrap();
    let consumed = store
        .create_enrollment_code(Some(600), None, T0)
        .await
        .unwrap();
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": consumed.enrollment_code,
    }))
    .unwrap();
    store.redeem_pairing_code(request, T0).await.unwrap();
    // Long past the short retention: expired and consumed codes go.
    let later = T0 + 10 * 24 * 60 * 60 * 1_000;
    // A code issued just before the sweep is still live and must survive it. Its suggested
    // Worker ID lets the redemption's returned identity be checked exactly.
    let live_worker = WorkerId::new("2222222222220000").unwrap();
    let live = store
        .create_enrollment_code(Some(600), Some(live_worker.clone()), later)
        .await
        .unwrap();
    let sweep = store
        .prune_retained(1_000, 0, artifacts_root(), 0, later)
        .await
        .unwrap();
    assert_eq!(sweep.pairing_codes, 2);

    // The live code is still redeemable after the sweep and produces the expected Worker.
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": live.enrollment_code,
    }))
    .unwrap();
    let (paired, _) = store.redeem_pairing_code(request, T0 + 1).await.unwrap();
    assert_eq!(paired.worker_id, live_worker);
    assert_eq!(
        store
            .authenticate_worker(paired.credential)
            .await
            .unwrap()
            .worker_id,
        live_worker
    );
}

/// An `Idempotency-Key` older than retention is forgotten; a recent one still replays.
#[tokio::test]
async fn old_idempotency_keys_are_pruned_and_recent_ones_replay() {
    let store = HubStore::open_in_memory().unwrap();
    let first = store
        .create_task(
            "old-key".into(),
            definition("old"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap()
        .0;

    // Replaying inside retention returns the originally committed Task.
    let replayed = store
        .create_task(
            "old-key".into(),
            definition("old"),
            store::access::Coordinator::Admin,
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(replayed.2, "an idempotent replay is flagged");
    assert_eq!(replayed.0.id, first.id);

    // After retention elapses the key is swept, so the same key re-applies as a new Task.
    let later = T0 + 8 * 24 * 60 * 60 * 1_000;
    let sweep = store
        .prune_retained(0, 7 * 24 * 60 * 60 * 1_000, artifacts_root(), 0, later)
        .await
        .unwrap();
    assert_eq!(sweep.idempotency_keys, 1);
    let fresh = store
        .create_task(
            "old-key".into(),
            definition("old"),
            store::access::Coordinator::Admin,
            later + 1,
        )
        .await
        .unwrap();
    assert!(!fresh.2, "the swept key no longer replays");
    assert_ne!(fresh.0.id, first.id);
}
