//! A Slot the Hub refuses as `SlotOccupied` is avoided so the Worker can claim on another
//! free Slot instead of retrying the same occupied Slot on every wakeup.

#![cfg(unix)]

use crate::support;

use std::time::Duration;

use protocol::SlotId;
use support::{eventually, Report};

const TASK: &str = "CDD5NYYMD1MVK3KK";

#[tokio::test(flavor = "multi_thread")]
async fn slot_occupied_claim_avoids_slot_and_claims_next_slot() {
    let mut hub = support::start_with_occupied_slots(&["slot-1"]).await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 2, &["sleep 30"]));
    let home = run.home.clone();

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));

    let first = hub.next_report().await;
    assert!(
        matches!(&first, Report::Claim { slot_id, .. } if slot_id == "slot-1"),
        "the first attempt uses the lowest free Slot: {first:?}"
    );
    let second = hub.next_report().await;
    assert!(
        matches!(&second, Report::Claim { slot_id, .. } if slot_id == "slot-2"),
        "after SlotOccupied the Worker avoids slot-1 and retries slot-2: {second:?}"
    );
    // Admission creates the directory before it atomically publishes task.json.
    let expected = vec![SlotId::new("slot-2")];
    assert!(
        eventually(
            || support::occupied_slots(&home) == expected,
            Duration::from_secs(5)
        )
        .await,
        "the claim on slot-2 is durably admitted: {:?}",
        support::occupied_slots(&home)
    );

    run.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_new_session_clears_slot_avoidance_and_retries_the_slot() {
    let mut hub = support::start_with_occupied_slots(&["slot-1"]).await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let home = run.home.clone();

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    let first = hub.next_report().await;
    assert!(
        matches!(&first, Report::Claim { slot_id, .. } if slot_id == "slot-1"),
        "the only Slot is attempted first: {first:?}"
    );
    // With only one Slot avoided there is nothing else to try locally.
    let extra = tokio::time::timeout(Duration::from_millis(400), hub.next_report()).await;
    assert!(
        extra.is_err(),
        "an avoided Slot with no alternative waits for a later wakeup: {extra:?}"
    );

    // The orphan claim is gone at the Hub; a new session clears the in-memory avoidance.
    hub.release_slot("slot-1");
    hub.disconnect_worker();
    hub.complete_restart_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));

    let retried = hub.next_report().await;
    assert!(
        matches!(&retried, Report::Claim { slot_id, .. } if slot_id == "slot-1"),
        "the new session retries slot-1: {retried:?}"
    );
    assert!(
        eventually(
            || home.worker_tasks_dir().join(TASK).exists(),
            Duration::from_secs(5)
        )
        .await,
        "the retried claim is admitted"
    );

    run.stop().await;
}
