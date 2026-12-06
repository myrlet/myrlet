//! `worker.yaml` reload: a scheduling-relevant change reconnects, a local-only change
//! applies without reconnecting, an invalid edit is ignored, and a committed Task keeps
//! its adapter across a reload.

#![cfg(unix)]

use crate::support;

use std::time::Duration;

use myrlet_protocol::ExecutorKind;
use myrlet_protocol::TaskId;
use myrlet_worker::TaskStore;
use myrlet_worker_daemon::credentials::save_credentials;
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::{eventually, temp_home, write_config, Report};
use tokio::sync::watch;

/// Read frames until one of `kind` arrives, skipping heartbeats.
async fn next_frame_of(hub: &mut support::StubHub, kind: &str) -> serde_json::Value {
    loop {
        let frame = hub.next_frame().await;
        if frame["kind"] == kind {
            return frame;
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scheduling_change_reconnects_with_the_new_inventory() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(&home.worker_credentials(), &support::credentials()).unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(hello["payload"]["inventory"]["slots"], 1);
    hub.send_frame(support::welcome_frame());

    // A Slot-count change is scheduling-relevant: it reconnects so `worker.hello` carries
    // the new inventory. There is no `worker.inventory` frame and no acknowledgement.
    write_config(&home, &support::process_yaml(&hub.url, 2, &["sleep 5"]));
    hub.expect_authorized().await;
    let hello = loop {
        let frame = hub.next_frame().await;
        assert_ne!(
            frame["kind"], "worker.inventory",
            "no inventory frame exists"
        );
        if frame["kind"] == "worker.hello" {
            break frame;
        }
    };
    assert_eq!(hello["payload"]["inventory"]["slots"], 2);

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_model_list_change_reconnects_with_the_new_inventory() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let hub_url = hub.url.clone();
    let yaml = |models: &str| {
        format!(
            "hub: {hub_url}\nslots: 1\nexecutors:\n  - kind: claude\n    path: /bin/true\n    models: [{models}]\n"
        )
    };
    write_config(&home, &yaml("model-a"));
    save_credentials(&home.worker_credentials(), &support::credentials()).unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(
        hello["payload"]["inventory"]["executors"][0]["models"],
        serde_json::json!(["model-a"])
    );
    hub.send_frame(support::welcome_frame());

    write_config(&home, &yaml("model-b"));
    hub.expect_authorized().await;
    let hello = next_frame_of(&mut hub, "worker.hello").await;
    assert_eq!(
        hello["payload"]["inventory"]["executors"][0]["models"],
        serde_json::json!(["model-b"])
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_scheduling_change_between_hello_and_welcome_reconnects_with_the_new_inventory() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(&home.worker_credentials(), &support::credentials()).unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .unwrap();
    let observer = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(hello["payload"]["inventory"]["slots"], 1);

    // The timeout and Slot count change in one reload. Observe that reload before welcome.
    let yaml = support::process_yaml(&hub.url, 2, &["sleep 5"]);
    write_config(&home, &format!("{yaml}shutdownTimeoutMs: 1234\n"));
    assert!(
        eventually(
            || observer.shutdown_timeout_ms() == 1234,
            Duration::from_secs(5)
        )
        .await
    );

    hub.send_frame(support::welcome_frame());
    hub.expect_authorized().await;
    let hello = next_frame_of(&mut hub, "worker.hello").await;
    assert_eq!(hello["payload"]["inventory"]["slots"], 2);

    shutdown.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("worker stopped")
        .expect("worker joined")
        .expect("clean shutdown");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_local_only_change_keeps_the_live_connection() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(
        &home,
        &format!(
            "hub: {}\nshutdownTimeoutMs: 30000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", \"sleep 5\"]\n",
            hub.url
        ),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;

    // Only the drain bound and the Executor args change: no reconnect, no new hello.
    write_config(
        &home,
        &format!(
            "hub: {}\nshutdownTimeoutMs: 1000\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", \"sleep 5\"]\n",
            hub.url
        ),
    );
    tokio::time::sleep(Duration::from_millis(1500)).await;
    // The session is still the original one: a new claim still works on it.
    hub.send_frame(support::wakeup_frame("task_still_live"));
    let claim = hub.next_report().await;
    assert!(
        matches!(&claim, Report::Claim { task_id, .. } if task_id == "task_still_live"),
        "the live connection still claims after a local-only change: {claim:?}"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_invalid_worker_yaml_edit_keeps_the_last_valid_configuration() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(&home.worker_credentials(), &support::credentials()).unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;

    write_config(&home, "hub: ftp://nope\n");
    hub.send_frame(support::wakeup_frame("task_invalid"));
    let claim = hub.next_report().await;
    assert!(
        matches!(&claim, Report::Claim { task_id, .. } if task_id == "task_invalid"),
        "the previous valid configuration still claims: {claim:?}"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_committed_task_keeps_its_adapter_across_a_config_reload() {
    let mut hub = support::start().await;
    let (directory, home) = temp_home();
    let counter = directory.path().join("runs.txt");
    let script = format!("echo run >> {}; sleep 5", counter.display());
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[script.as_str()]),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("task_lifecycle"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let registered = home.worker_tasks_dir().join("task_lifecycle/task.json");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !registered.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(registered.exists(), "the Task is registered on disk");

    // Reload to a configuration whose Executor `path` differs; the running Task's adapter
    // is pinned, so cancellation still reaches the original process group.
    write_config(
        &home,
        &format!(
            "hub: {}\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/true\n",
            hub.url
        ),
    );
    tokio::time::sleep(Duration::from_millis(500)).await;

    hub.send_frame(support::hub_frame(
        "task.cancel",
        serde_json::json!({ "taskId": "task_lifecycle", "reason": "operator" }),
    ));
    let cancelled = next_frame_of(&mut hub, "task.cancelled").await;
    assert_eq!(cancelled["payload"]["taskId"], "task_lifecycle");
    assert_eq!(
        cancelled["payload"]["state"], "confirmed",
        "the pinned adapter cancelled the running process: {cancelled}"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_response_across_a_reload_uses_the_claimed_adapter() {
    let mut hub = support::start_with_held_claim().await;
    let (directory, home) = temp_home();
    let old_runs = directory.path().join("old-runs.txt");
    let new_runs = directory.path().join("new-runs.txt");
    let old_script = format!("echo old >> {}; sleep 5", old_runs.display());
    let new_script = format!("echo new >> {}; sleep 5", new_runs.display());
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[old_script.as_str()]),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).unwrap();
    let config = WorkerConfig::load(&home.worker_config()).unwrap();
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;

    hub.send_frame(support::wakeup_frame("task_held"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    // The Hub committed the claim but its response is delayed. Replace the Executor before
    // admitting it; the Task must still start through the adapter captured with the claim.
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[new_script.as_str()]),
    );
    tokio::time::sleep(Duration::from_millis(1300)).await;
    hub.release_claim();

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while !old_runs.exists() && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert!(old_runs.exists(), "the claimed adapter must start the Task");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(
        !new_runs.exists(),
        "a delayed claim must not be re-dispatched through the reloaded adapter"
    );

    support::stop_worker(worker, shutdown).await;
}

/// The claim was selected while `process` was the default Executor. The Hub commits it as
/// `codex`, and a reload reorders the Executors so `codex` becomes the new default before the
/// held response arrives. Admission must start the `codex` adapter captured with the claim,
/// never the `process` adapter that was the default when the claim was sent.
#[tokio::test(flavor = "multi_thread")]
async fn a_claim_selected_before_a_default_reorder_admits_the_snapshotted_adapter() {
    let mut hub = support::start_with_held_codex_claim().await;
    let (directory, home) = temp_home();
    let process_marker = directory.path().join("process-ran");
    let codex_marker = directory.path().join("codex-ran");
    let fake_codex = directory.path().join("codex");
    std::fs::write(
        &fake_codex,
        format!(
            "#!/bin/sh\n: > '{}'\nexec sleep 5\n",
            codex_marker.display()
        ),
    )
    .expect("write fake codex");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&fake_codex, std::fs::Permissions::from_mode(0o755))
            .expect("chmod");
    }
    let process_block = format!(
        "  - kind: process\n    path: /bin/sh\n    args: [\"-c\", \": > '{}'; sleep 5\"]\n",
        process_marker.display()
    );
    let codex_block = format!("  - kind: codex\n    path: {}\n", fake_codex.display());
    let hub_url = hub.url.clone();
    let config_yaml = move |first: &str, second: &str| {
        format!("hub: {hub_url}\nslots: 1\nexecutors:\n{first}{second}")
    };
    write_config(&home, &config_yaml(&process_block, &codex_block));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(
        home.clone(),
        config,
        support::credentials(),
        support::boundary(),
    )
    .expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("task_snapshot"));
    assert!(
        matches!(hub.next_report().await, Report::Claim { task_id, .. } if task_id == "task_snapshot")
    );

    // Reorder while the committed response is still held: `codex` is now the default.
    write_config(&home, &config_yaml(&codex_block, &process_block));
    tokio::time::sleep(Duration::from_millis(1300)).await;
    hub.release_claim();

    assert!(
        eventually(|| codex_marker.exists(), Duration::from_secs(5)).await,
        "the codex adapter captured with the claim must start the Task"
    );
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(
        !process_marker.exists(),
        "the claim-time default adapter must not start the committed codex Task"
    );
    let record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("task_snapshot"))
        .expect("registered Task");
    assert_eq!(record.executor_kind, ExecutorKind::Codex);

    support::stop_worker(worker, shutdown).await;
}
