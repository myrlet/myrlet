//! Drain mode driven through the real `SIGUSR1` path: the processor keeps its session but
//! stops taking new work, and an in-flight claim keeps its recovery behavior.
//!
//! `SIGUSR1` is process-wide, so these tests live in their own test binary (no other Worker
//! runs in the same process) and take turns on one static lock inside it.
#![cfg(unix)]

use crate::support;

use std::time::Duration;

use protocol::{LifecycleEvent, RoundEndReason};
use support::{eventually, Report};

/// Serialize the process-wide signal across the tests in this binary.
static DRAIN_TEST_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Raise the drain signal and give the signal watcher a chance to observe it.
async fn enter_drain() {
    // SAFETY: `raise` sends a signal to the current process; it touches no memory.
    unsafe {
        libc::raise(libc::SIGUSR1);
    }
    tokio::time::sleep(Duration::from_millis(150)).await;
}

/// Drain mode stops new work without exiting: a wakeup during drain is ignored (no claim),
/// and the same runtime still claims after it is no longer draining in a fresh process.
#[tokio::test(flavor = "multi_thread")]
async fn a_draining_worker_ignores_wakeups_and_keeps_its_session() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let home = run.home.clone();

    hub.complete_handshake().await;

    enter_drain().await;

    // While draining, a wakeup is not turned into a claim.
    hub.send_frame(support::wakeup_frame("KHWMN3BFMAXTGP0E"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a draining Worker must not claim"
    );
    assert!(
        !home.worker_tasks_dir().join("KHWMN3BFMAXTGP0E").exists(),
        "an ignored wakeup registers no Task"
    );

    // The session is still live: a heartbeat keeps flowing rather than the Worker exiting.
    let frame = tokio::time::timeout(Duration::from_secs(5), hub.next_frame())
        .await
        .expect("the draining Worker keeps heartbeating");
    assert_eq!(frame["kind"], "worker.heartbeat");

    run.stop().await;
}

/// Drain stops new work but does not abandon the Slot that is already running: the existing
/// claim finishes and converges Settle + Finish while a later wakeup is refused.
#[tokio::test(flavor = "multi_thread")]
async fn a_draining_worker_finishes_its_existing_claim_and_refuses_new_claims() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let (directory, home) = support::temp_home();
    let release = directory.path().join("release");
    let script = format!(
        "while [ ! -f '{}' ]; do sleep 0.05; done",
        release.display()
    );
    let yaml = support::process_yaml(&hub.url, 1, &[script.as_str()]);
    let run = support::boot_in(directory, home, &yaml, None);
    let home = run.home.clone();

    hub.complete_handshake().await;

    const ACTIVE: &str = "0NSZPHX8B00X2CK8";
    const REFUSED: &str = "M3KY34JRCK61T1BY";
    hub.send_frame(support::wakeup_frame(ACTIVE));
    assert!(
        matches!(hub.next_report().await, Report::Claim { task_id, .. } if task_id == ACTIVE),
        "the active Task is claimed before drain"
    );
    let began = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Report::Lifecycle {
                task_id,
                event:
                    LifecycleEvent::Begin {
                        round_number: 1, ..
                    },
                ..
            } = hub.next_report().await
            {
                if task_id == ACTIVE {
                    return;
                }
            }
        }
    })
    .await;
    assert!(
        began.is_ok(),
        "the active claim opened Round 1 before drain"
    );

    enter_drain().await;

    hub.send_frame(support::wakeup_frame(REFUSED));
    let ignored = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(ignored, Ok(Report::Claim { .. })),
        "a wakeup arriving during drain must not claim: {ignored:?}"
    );
    assert!(!home.worker_tasks_dir().join(REFUSED).exists());

    std::fs::write(&release, b"go").expect("release the existing execution");
    let mut saw_settle = false;
    let mut saw_finish = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !saw_finish {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "the existing claim did not finish while draining"
        );
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle {
                task_id,
                event:
                    LifecycleEvent::Settle {
                        round_number: 1,
                        reason,
                    },
                ..
            }) if task_id == ACTIVE => {
                assert_eq!(reason, RoundEndReason::Closed);
                saw_settle = true;
            }
            Ok(Report::Lifecycle {
                task_id,
                event: LifecycleEvent::Finish,
                ..
            }) if task_id == ACTIVE => saw_finish = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(saw_settle, "the existing claim settled while draining");
    assert!(saw_finish, "the existing claim finished while draining");
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the drained Slot is released after Finish"
    );

    run.stop().await;
}

/// Drain keeps cancellation handling live for work already claimed: an explicit Hub cancel
/// still terminates the existing execution through the normal path and converges Finish.
#[tokio::test(flavor = "multi_thread")]
async fn a_draining_worker_still_cancels_an_existing_claim() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let run = support::boot(
        &hub,
        &support::process_yaml(
            &hub.url,
            1,
            &["trap 'exit 0' TERM; while :; do sleep 0.05; done"],
        ),
    );
    let home = run.home.clone();

    hub.complete_handshake().await;

    const TASK: &str = "QMRV7X9ZK2NDP4AE";
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let began = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Report::Lifecycle {
                task_id,
                event:
                    LifecycleEvent::Begin {
                        round_number: 1, ..
                    },
                ..
            } = hub.next_report().await
            {
                if task_id == TASK {
                    return;
                }
            }
        }
    })
    .await;
    assert!(
        began.is_ok(),
        "the existing claim opened Round 1 before drain"
    );

    enter_drain().await;
    hub.send_frame(hub.cancel_frame(TASK));
    let cancelled = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            let frame = hub.next_frame_within(Duration::from_secs(3600)).await;
            if frame["kind"] == "task.cancelled" && frame["payload"]["taskId"] == TASK {
                return frame["payload"].clone();
            }
        }
    })
    .await
    .expect("the draining Worker still answers cancellation");
    assert_eq!(cancelled["state"], "confirmed", "{cancelled}");

    let mut saw_settle = false;
    let mut saw_finish = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !saw_finish {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        assert!(
            !remaining.is_zero(),
            "the cancelled claim did not converge while draining"
        );
        match tokio::time::timeout(remaining, hub.next_report()).await {
            Ok(Report::Lifecycle {
                task_id,
                event:
                    LifecycleEvent::Settle {
                        round_number: 1,
                        reason,
                    },
                ..
            }) if task_id == TASK => {
                assert_eq!(reason, RoundEndReason::Cancelled);
                saw_settle = true;
            }
            Ok(Report::Lifecycle {
                task_id,
                event: LifecycleEvent::Finish,
                ..
            }) if task_id == TASK => saw_finish = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(saw_settle, "the drained cancellation settled Round 1");
    assert!(saw_finish, "the drained cancellation finished");
    assert!(
        eventually(
            || support::occupied_slots(&home).is_empty(),
            Duration::from_secs(5)
        )
        .await,
        "the cancelled Slot is released after Finish"
    );

    run.stop().await;
}

/// A claim already sent when drain begins is still adopted, and no subsequent new claim
/// is initiated. The held-claim stub keeps the response outstanding, so drain is entered
/// while the claim is genuinely in flight.
#[tokio::test(flavor = "multi_thread")]
async fn drain_during_an_in_flight_claim_adopts_it_but_sends_no_new_claim() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start_with_held_claim().await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let home = run.home.clone();

    hub.complete_handshake().await;

    // A wakeup sends a claim that the stub holds open; it is in flight with `sent = true`.
    hub.send_frame(support::wakeup_frame("0NSZPHX8B00X2CK8"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // Drain while the claim is still outstanding.
    enter_drain().await;

    // Release the committed response: the in-flight claim is adopted, not dropped.
    hub.release_claim();
    assert!(
        eventually(
            || home.worker_tasks_dir().join("0NSZPHX8B00X2CK8").exists(),
            Duration::from_secs(5)
        )
        .await,
        "a claim committed before drain is adopted"
    );

    // A new wakeup while draining is ignored: no claim, no registration.
    hub.send_frame(support::wakeup_frame("M3KY34JRCK61T1BY"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a draining Worker must not send a new claim"
    );
    assert!(
        !home.worker_tasks_dir().join("M3KY34JRCK61T1BY").exists(),
        "a wakeup during drain registers no Task"
    );

    run.stop().await;
}

/// Drain entered before a pending claim is ever sent suppresses that claim entirely: no
/// Hub Claim call, no registration. This is the never-sent side of the drain/claim race.
#[tokio::test(flavor = "multi_thread")]
async fn drain_before_a_claim_is_sent_suppresses_it() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let home = run.home.clone();

    hub.complete_handshake().await;

    // Enter drain before any wakeup, then deliver one: nothing may be claimed.
    enter_drain().await;
    hub.send_frame(support::wakeup_frame("P78XT89J5WSGBH5P"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "no claim is sent for a wakeup that arrives after drain"
    );
    assert!(!home.worker_tasks_dir().join("P78XT89J5WSGBH5P").exists());

    run.stop().await;
}

/// A claim admitted into `pending_claim` and never attempted is dropped by drain without any
/// Claim request: the never-attempted side of the drain/claim race at the runtime level (the
/// unit test in `session_coordinator` covers the token-loss variant directly).
#[tokio::test(flavor = "multi_thread")]
async fn a_never_attempted_claim_is_dropped_by_drain_without_a_claim_request() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let home = run.home.clone();

    hub.complete_handshake().await;

    // Enter drain before any wakeup, then deliver one: the claim is admitted from the wakeup
    // but the drain decision drops it before any request is attempted.
    enter_drain().await;
    hub.send_frame(support::wakeup_frame("DC1RYFN4Q73Q49YH"));
    let claim = tokio::time::timeout(Duration::from_millis(700), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a never-attempted claim under drain sends no Claim request: {claim:?}"
    );
    assert!(
        !home.worker_tasks_dir().join("DC1RYFN4Q73Q49YH").exists(),
        "a dropped claim registers no Task"
    );

    run.stop().await;
}

/// An uncertain claim delivery (the Hub committed but the reply was lost) keeps its
/// retry/recovery behavior even when drain begins after the claim was sent. Drain must not
/// discard an already-sent delivery whose outcome is unknown.
#[tokio::test(flavor = "multi_thread")]
async fn an_uncertain_claim_still_replays_after_drain() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start_with_lost_claim_reply().await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let home = run.home.clone();

    hub.complete_handshake().await;

    // The stub commits the Task but answers with a server error, so the outcome is unknown.
    hub.send_frame(support::wakeup_frame("TXNRVTWY05KE4MAP"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // Drain begins after the claim was sent. The pending claim must survive: it may have
    // committed, so drain does not discard it.
    enter_drain().await;

    // The reconnecting session replays the claim and adopts the committed Task, even though
    // the Worker is draining. This is the existing uncertain-recovery path, unchanged.
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    hub.rotate_connection("conn_replay_drain");
    hub.send_welcome(5_000, 20_000);

    let replay = hub.next_report().await;
    assert!(
        matches!(&replay, Report::Claim { task_id, connection_id, .. }
            if task_id == "TXNRVTWY05KE4MAP" && connection_id.as_deref() == Some("conn_replay_drain")),
        "the uncertain claim is replayed on the new connection while draining: {replay:?}"
    );
    assert!(
        eventually(
            || home.worker_tasks_dir().join("TXNRVTWY05KE4MAP").exists(),
            Duration::from_secs(5)
        )
        .await,
        "the replayed claim is adopted even though the Worker is draining"
    );

    run.stop().await;
}
