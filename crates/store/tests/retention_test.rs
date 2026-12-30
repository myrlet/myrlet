//! Expire bookkeeping without disturbing live state.

use protocol::{PairWorkerRequest, WorkerId};
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::archive::artifacts_root;
use common::task::definition;
use common::T0;

const RETENTION_MS: i64 = 1_000;

/// Expired and consumed pairing codes are pruned; a live unredeemed code survives.
#[tokio::test]
async fn expired_and_consumed_pairing_codes_are_pruned() {
    let store = HubStore::open_in_memory().unwrap();
    // One code expires immediately, one is redeemed, one stays live.
    store
        .create_enrollment_code(Some(1), None, false, T0)
        .await
        .unwrap();
    let consumed = store
        .create_enrollment_code(Some(600), None, false, T0)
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
        .create_enrollment_code(Some(600), Some(live_worker.clone()), false, later)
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
            store::access::Coordinator::admin(),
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
            store::access::Coordinator::admin(),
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
            store::access::Coordinator::admin(),
            later + 1,
        )
        .await
        .unwrap();
    assert!(!fresh.2, "the swept key no longer replays");
    assert_ne!(fresh.0.id, first.id);
}

/// Enrollment and idempotency retention boundaries are strict: rows exactly at the cutoff
/// survive and are removed only after their age exceeds the configured retention.
#[tokio::test]
async fn enrollment_and_idempotency_cutoffs_are_strict() {
    let store = HubStore::open_in_memory().unwrap();
    let now = T0 + 10_000;
    let cutoff = now - RETENTION_MS;

    let _expired_older = store
        .create_enrollment_code(Some(1), None, false, cutoff - 1_001)
        .await
        .unwrap();
    let expired_boundary = store
        .create_enrollment_code(Some(1), None, false, cutoff - 1_000)
        .await
        .unwrap();
    let expired_newer = store
        .create_enrollment_code(Some(1), None, false, cutoff - 999)
        .await
        .unwrap();
    let consumed_older = store
        .create_enrollment_code(Some(600), None, false, cutoff - 10_000)
        .await
        .unwrap();
    let consumed_boundary = store
        .create_enrollment_code(Some(600), None, false, cutoff - 10_000)
        .await
        .unwrap();
    let live = store
        .create_enrollment_code(Some(600), None, false, now)
        .await
        .unwrap();
    assert_eq!(expired_boundary.expires_at_ms, cutoff);
    assert_eq!(expired_newer.expires_at_ms, cutoff + 1);
    for (code, consumed_at_ms) in [
        (&consumed_older.enrollment_code, cutoff - 1),
        (&consumed_boundary.enrollment_code, cutoff),
    ] {
        let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
            "enrollmentCode": code,
        }))
        .unwrap();
        store
            .redeem_pairing_code(request, consumed_at_ms)
            .await
            .unwrap();
    }

    let old_definition = definition("idempotent older");
    let old_task = store
        .create_task(
            "older-key".into(),
            old_definition.clone(),
            store::access::Coordinator::admin(),
            cutoff - 1,
        )
        .await
        .unwrap()
        .0
        .id;
    let boundary_definition = definition("idempotent boundary");
    let boundary_task = store
        .create_task(
            "boundary-key".into(),
            boundary_definition.clone(),
            store::access::Coordinator::admin(),
            cutoff,
        )
        .await
        .unwrap()
        .0
        .id;
    let recent_task = store
        .create_task(
            "recent-key".into(),
            definition("idempotent recent"),
            store::access::Coordinator::admin(),
            cutoff + 1,
        )
        .await
        .unwrap()
        .0
        .id;

    let first = store
        .prune_retained(RETENTION_MS, RETENTION_MS, artifacts_root(), 0, now)
        .await
        .unwrap();
    assert_eq!(first.pairing_codes, 2);
    assert_eq!(first.idempotency_keys, 1);

    let replay = store
        .create_task(
            "boundary-key".into(),
            boundary_definition,
            store::access::Coordinator::admin(),
            now + 1,
        )
        .await
        .unwrap();
    assert!(replay.2, "an exact-cutoff key still replays");
    assert_eq!(replay.0.id, boundary_task);
    let recent = store
        .create_task(
            "recent-key".into(),
            definition("idempotent recent"),
            store::access::Coordinator::admin(),
            now + 1,
        )
        .await
        .unwrap();
    assert!(recent.2, "a younger key still replays");
    assert_eq!(recent.0.id, recent_task);
    let reused = store
        .create_task(
            "older-key".into(),
            old_definition,
            store::access::Coordinator::admin(),
            now + 1,
        )
        .await
        .unwrap();
    assert!(!reused.2, "a key swept on the first pass applies afresh");
    assert_ne!(reused.0.id, old_task);

    let second = store
        .prune_retained(RETENTION_MS, RETENTION_MS, artifacts_root(), 0, now + 1)
        .await
        .unwrap();
    assert_eq!(
        second.pairing_codes, 2,
        "exact-cutoff expired and consumed codes cross the strict cutoff"
    );
    assert_eq!(second.idempotency_keys, 1);

    let redeemer: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": live.enrollment_code,
    }))
    .unwrap();
    assert!(store.redeem_pairing_code(redeemer, now + 2).await.is_ok());
    assert!(
        store
            .create_task(
                "recent-key".into(),
                definition("idempotent recent"),
                store::access::Coordinator::admin(),
                now + 2,
            )
            .await
            .unwrap()
            .2
    );
}
