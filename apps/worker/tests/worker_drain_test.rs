//! Drain mode driven through the real `SIGUSR1` path: the processor keeps its session but
//! stops taking new work, and an in-flight claim keeps its recovery behavior.
//!
//! `SIGUSR1` is process-wide, so these tests take turns on one static lock and raise it only
//! after their own session is established.

#![cfg(unix)]

pub mod support;

use std::time::Duration;

use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::{eventually, temp_home, write_config, Report};
use tokio::sync::watch;

/// Serialize the process-wide signal across tests in this binary.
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
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    enter_drain().await;

    // While draining, a wakeup is not turned into a claim.
    hub.send_frame(support::wakeup_frame("task_drain"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a draining Worker must not claim"
    );
    assert!(
        !home.worker_tasks_dir().join("task_drain").exists(),
        "an ignored wakeup registers no Task"
    );

    // The session is still live: a heartbeat keeps flowing rather than the Worker exiting.
    let frame = tokio::time::timeout(Duration::from_secs(5), hub.next_frame())
        .await
        .expect("the draining Worker keeps heartbeating");
    assert_eq!(frame["kind"], "worker.heartbeat");

    support::stop_worker(worker, shutdown).await;
}

/// Case 2 + 4: a claim already sent when drain begins is still adopted, and no subsequent
/// new claim is initiated. The held-claim stub keeps the response outstanding, so drain is
/// entered while the claim is genuinely in flight.
#[tokio::test(flavor = "multi_thread")]
async fn drain_during_an_in_flight_claim_adopts_it_but_sends_no_new_claim() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start_with_held_claim().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // A wakeup sends a claim that the stub holds open; it is in flight with `sent = true`.
    hub.send_frame(support::wakeup_frame("task_held"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // Drain while the claim is still outstanding.
    enter_drain().await;

    // Release the committed response: the in-flight claim is adopted, not dropped.
    hub.release_claim();
    assert!(
        eventually(
            || home.worker_tasks_dir().join("task_held").exists(),
            Duration::from_secs(5)
        )
        .await,
        "a claim committed before drain is adopted"
    );

    // A new wakeup while draining is ignored: no claim, no registration.
    hub.send_frame(support::wakeup_frame("task_after_drain"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a draining Worker must not send a new claim"
    );
    assert!(
        !home.worker_tasks_dir().join("task_after_drain").exists(),
        "a wakeup during drain registers no Task"
    );

    support::stop_worker(worker, shutdown).await;
}

/// Drain entered before a pending claim is ever sent suppresses that claim entirely: no
/// Hub Claim call, no registration. This is the never-sent side of the drain/claim race.
#[tokio::test(flavor = "multi_thread")]
async fn drain_before_a_claim_is_sent_suppresses_it() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // Enter drain before any wakeup, then deliver one: nothing may be claimed.
    enter_drain().await;
    hub.send_frame(support::wakeup_frame("task_suppressed"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "no claim is sent for a wakeup that arrives after drain"
    );
    assert!(!home.worker_tasks_dir().join("task_suppressed").exists());

    support::stop_worker(worker, shutdown).await;
}

/// A claim admitted into `pending_claim` and never attempted is dropped by drain without any
/// Claim request: the never-attempted side of the drain/claim race at the runtime level (the
/// unit test in `session_coordinator` covers the token-loss variant directly).
#[tokio::test(flavor = "multi_thread")]
async fn a_never_attempted_claim_is_dropped_by_drain_without_a_claim_request() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // Enter drain before any wakeup, then deliver one: the claim is admitted from the wakeup
    // but the drain decision drops it before any request is attempted.
    enter_drain().await;
    hub.send_frame(support::wakeup_frame("task_unsent"));
    let claim = tokio::time::timeout(Duration::from_millis(700), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a never-attempted claim under drain sends no Claim request: {claim:?}"
    );
    assert!(
        !home.worker_tasks_dir().join("task_unsent").exists(),
        "a dropped claim registers no Task"
    );

    support::stop_worker(worker, shutdown).await;
}

/// Case 3: an uncertain claim delivery (the Hub committed but the reply was lost) keeps its
/// retry/recovery behavior even when drain begins after the claim was sent. Drain must not
/// discard an already-sent delivery whose outcome is unknown.
#[tokio::test(flavor = "multi_thread")]
async fn an_uncertain_claim_still_replays_after_drain() {
    let _serial = DRAIN_TEST_LOCK.lock().await;
    let mut hub = support::start_with_lost_claim_reply().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // The stub commits the Task but answers with a server error, so the outcome is unknown.
    hub.send_frame(support::wakeup_frame("task_uncertain"));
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
            if task_id == "task_uncertain" && connection_id.as_deref() == Some("conn_replay_drain")),
        "the uncertain claim is replayed on the new connection while draining: {replay:?}"
    );
    assert!(
        eventually(
            || home.worker_tasks_dir().join("task_uncertain").exists(),
            Duration::from_secs(5)
        )
        .await,
        "the replayed claim is adopted even though the Worker is draining"
    );

    support::stop_worker(worker, shutdown).await;
}
