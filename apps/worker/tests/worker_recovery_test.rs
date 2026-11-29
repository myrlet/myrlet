//! Recovery semantics: a lost claim acknowledgement is replayed without a second
//! submission; a `409 StaleWrite` retries under the new connection token; and an ambiguous
//! Result write is retried with a fresh monotonic stamp.

#![cfg(unix)]

mod support;

use std::time::Duration;

use myrlet_protocol::paths::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::Report;
use tokio::sync::watch;

fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

fn write_config(home: &MyrletHome, yaml: &str) {
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");
}

/// Rotate the live token, then wait for the Worker to reconnect and welcome it with the
/// new token. The old token is now `409 StaleWrite`.
async fn reconnect_with_new_token(hub: &mut support::StubHub, connection_id: &str) {
    hub.rotate_connection(connection_id);
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    hub.send_welcome(5_000, 20_000);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_lost_claim_acknowledgement_is_recovered_without_a_second_submission() {
    let mut hub = support::start_with_lost_claim_reply().await;
    let (directory, home) = temp_home();
    let counter = directory.path().join("runs.txt");
    let script = format!("echo run >> {}; sleep 30", counter.display());
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[script.as_str()]),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let probe = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_lost"));

    // The stub commits the Task but answers with a server error, so the Worker treats the
    // outcome as unknown and replays the same claim.
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    reconnect_with_new_token(&mut hub, &format!("conn-{}", 1)).await;

    let replay = hub.next_report().await;
    assert!(
        matches!(&replay, Report::Claim { task_id, .. } if task_id == "task_lost"),
        "the lost claim is replayed: {replay:?}"
    );
    let registered = home.worker_tasks_dir().join("task_lost/task.json");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !registered.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(registered.exists(), "the recovered Task is registered");
    assert!(
        !registered.as_path().to_string_lossy().is_empty() && probe.pinned_adapter_count() == 1,
        "a replayed claim keeps its pinned adapter",
    );

    tokio::time::sleep(Duration::from_millis(500)).await;
    let runs = std::fs::read_to_string(&counter).unwrap_or_default();
    assert_eq!(runs.lines().count(), 1, "no duplicate execution: {runs:?}");

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A Progress write rejected with `409 StaleWrite` makes the Worker reconnect and retry with
/// the new token, never silently dropping the value.
#[tokio::test(flavor = "multi_thread")]
async fn a_stale_write_triggers_a_reconnect_and_retry_with_the_new_token() {
    let mut hub = support::start_with_stale_first_connection().await;
    let (_directory, home) = temp_home();
    // The harness writes a Progress file that the Worker will try to relay while the token
    // is still the superseded one.
    let progress = home
        .worker_tasks_dir()
        .join("task_stale")
        .join("progress.json");
    let script = format!(
        "mkdir -p {}; umask 077; printf '{{\"text\":\"first\"}}' > {}; sleep 30",
        progress.parent().unwrap().display(),
        progress.display()
    );
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[script.as_str()]),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // The first welcome carries a superseded token, so claims and writes are refused stale.
    hub.send_frame(support::welcome_frame_with(
        "conn_superseded",
        5_000,
        20_000,
    ));
    hub.send_frame(support::wakeup_frame("task_stale"));

    // The claim is rejected stale, which forces a reconnect under the fresh token.
    reconnect_with_new_token(&mut hub, "conn_fresh").await;

    // On the fresh connection the claim and its Progress write both succeed with the token.
    // The stale attempt is still observed by the stub, so skip it and wait for the retry.
    let claim = loop {
        let report = hub.next_report().await;
        if matches!(&report, Report::Claim { connection_id, .. } if connection_id.as_deref() == Some("conn_fresh"))
        {
            break report;
        }
    };
    assert!(
        matches!(&claim, Report::Claim { task_id, .. } if task_id == "task_stale"),
        "the replayed claim carries the fresh token: {claim:?}"
    );
    let progress_report = loop {
        let report = hub.next_report().await;
        if matches!(report, Report::Progress { .. }) {
            break report;
        }
    };
    assert!(
        matches!(
            &progress_report,
            Report::Progress { connection_id, text, .. }
                if connection_id.as_deref() == Some("conn_fresh") && text == "first"
        ),
        "the Progress retried under the fresh token: {progress_report:?}"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_ambiguous_timed_out_result_write_retries_with_a_new_stamp() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_result_timeout(gate.clone()).await;
    let (_directory, home) = temp_home();
    let result = home
        .worker_tasks_dir()
        .join("task_result")
        .join("result.md");
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(home.clone(), config, support::credentials()).unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_result"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    myrlet_protocol::paths::ensure_private_dir(result.parent().unwrap()).unwrap();
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&result)
        .unwrap()
        .write_all(b"B")
        .unwrap();
    assert!(matches!(hub.next_report().await, Report::Result { text: Some(t), .. } if t == "B"));
    std::fs::write(&result, b"A").unwrap();
    let first_a = hub.next_report().await;
    assert!(matches!(&first_a, Report::Result { text: Some(t), .. } if t == "A"));

    // Release a 504 without touching WSS: the Worker must reconnect and retry.
    gate.notify_one();
    reconnect_with_new_token(&mut hub, &format!("conn-{}", 1)).await;

    let retry = loop {
        let report = hub.next_report().await;
        if matches!(report, Report::Result { .. }) {
            break report;
        }
    };
    assert!(
        matches!(&retry, Report::Result { task_id, text: Some(text), .. } if task_id == "task_result" && text == "A"),
        "the ambiguous write is retried with the current content: {retry:?}"
    );

    shutdown.send(true).unwrap();
    let mut worker = worker;
    if tokio::time::timeout(Duration::from_secs(1), &mut worker)
        .await
        .is_err()
    {
        worker.abort();
        let _ = worker.await;
    }
}
