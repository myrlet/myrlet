//! Retention: the event log keeps exactly the backfillable window, and expired
//! bookkeeping rows are removed without disturbing live state.

use myrlet_protocol::{PairWorkerRequest, WorkerId};
use myrlet_store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::definition;

const T0: i64 = 1_764_070_000_000;

fn artifacts_root() -> std::path::PathBuf {
    std::path::PathBuf::from("/nonexistent-myrlet-artifacts")
}

async fn ready_task(store: &HubStore, key: &str) {
    store
        .create_task(key.into(), definition(key), None, T0)
        .await
        .unwrap();
}

/// The event log keeps exactly the newest `window` rows, matching `CursorExpired`.
#[tokio::test]
async fn event_log_is_trimmed_to_the_retained_window() {
    let store = HubStore::open_in_memory().unwrap();
    // Each ready Task emits `task.created` + `task.queued`, so ten Tasks make twenty events.
    for index in 0..10 {
        ready_task(&store, &format!("t{index}")).await;
    }
    let latest = store.latest_seq().await.unwrap();
    assert_eq!(latest, 20);

    let sweep = store
        .prune_retained(5, 0, 0, artifacts_root(), 0, T0)
        .await
        .unwrap();
    assert_eq!(sweep.events, 15, "twenty events, five retained");

    // Inside the window, backfill still replays from the oldest retained sequence.
    let backfill = store.list_events_after(15, 100, 5).await.unwrap();
    assert_eq!(backfill.len(), 5);
    // At or before the oldest retained sequence the cursor still resolves; older fails.
    let after_oldest = store.list_events_after(16, 100, 5).await.unwrap();
    assert_eq!(after_oldest.len(), 4);
    assert_eq!(
        after_oldest.first().map(|event| event.seq),
        Some(17),
        "the page starts strictly after the requested sequence"
    );
    assert!(matches!(
        store.list_events_after(0, 100, 5).await,
        Err(myrlet_store::StoreError::CursorExpired)
    ));

    // A second sweep at the same window deletes nothing more.
    let again = store
        .prune_retained(5, 0, 0, artifacts_root(), 0, T0)
        .await
        .unwrap();
    assert_eq!(again.events, 0);
    assert_eq!(store.latest_seq().await.unwrap(), latest);
}

/// Retention never reuses a sequence number after trimming.
#[tokio::test]
async fn trimmed_events_keep_monotonic_sequences() {
    let store = HubStore::open_in_memory().unwrap();
    for index in 0..4 {
        ready_task(&store, &format!("t{index}")).await;
    }
    let before = store.latest_seq().await.unwrap();
    store
        .prune_retained(1, 0, 0, artifacts_root(), 0, T0)
        .await
        .unwrap();
    ready_task(&store, "next").await;
    let after = store.latest_seq().await.unwrap();
    assert_eq!(
        after,
        before + 2,
        "new events continue past the trimmed range"
    );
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
    store
        .redeem_pairing_code("hub_1".into(), request, T0)
        .await
        .unwrap();
    // Long past the short retention: expired and consumed codes go.
    let later = T0 + 10 * 24 * 60 * 60 * 1_000;
    // A code issued just before the sweep is still live and must survive it. Its suggested
    // Worker ID lets the redemption's returned identity be checked exactly.
    let live_worker = WorkerId::new("wkr_222222222222");
    let live = store
        .create_enrollment_code(Some(600), Some(live_worker.clone()), later)
        .await
        .unwrap();
    let sweep = store
        .prune_retained(0, 1_000, 0, artifacts_root(), 0, later)
        .await
        .unwrap();
    assert_eq!(sweep.pairing_codes, 2);

    // The live code is still redeemable after the sweep and produces the expected Worker.
    let request: PairWorkerRequest = serde_json::from_value(serde_json::json!({
        "enrollmentCode": live.enrollment_code,
    }))
    .unwrap();
    let (paired, _) = store
        .redeem_pairing_code("hub_1".into(), request, T0 + 1)
        .await
        .unwrap();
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
        .create_task("old-key".into(), definition("old"), None, T0)
        .await
        .unwrap()
        .0;

    // Replaying inside retention returns the originally committed Task.
    let replayed = store
        .create_task("old-key".into(), definition("old"), None, T0 + 1)
        .await
        .unwrap();
    assert!(replayed.2, "an idempotent replay is flagged");
    assert_eq!(replayed.0.id, first.id);

    // After retention elapses the key is swept, so the same key re-applies as a new Task.
    let later = T0 + 8 * 24 * 60 * 60 * 1_000;
    let sweep = store
        .prune_retained(0, 0, 7 * 24 * 60 * 60 * 1_000, artifacts_root(), 0, later)
        .await
        .unwrap();
    assert_eq!(sweep.idempotency_keys, 1);
    let fresh = store
        .create_task("old-key".into(), definition("old"), None, later + 1)
        .await
        .unwrap();
    assert!(!fresh.2, "the swept key no longer replays");
    assert_ne!(fresh.0.id, first.id);
}
