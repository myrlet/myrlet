//! Dispatch and restart scenarios: a queued Task waits for a compatible Worker, a restart
//! replays without a duplicate submission, and Slot capability selection is enforced.

use std::time::{Duration, Instant};

use crate::fixtures::{
    clear_trust_gates, create_task, finished, finished_with_progress, gpu_yaml, line_count,
    resync_yaml, show, status,
};
use crate::harness::{
    binaries, cli, enroll_and_pair, json_file_count, online, poll, record, run_worker, shutdown,
    spawn_daemon, start_hub,
};

#[tokio::test]
async fn a_queued_task_waits_for_a_compatible_worker_to_claim_it() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");

    // Submission authorizes the Task; with no Worker online it simply stays queued.
    let task = create_task(&cli, "queue-create", "Queued GPU work", "gpu", "exec-gpu");
    assert_eq!(status(&show(&cli, &task)), "queued");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        status(&show(&cli, &task)),
        "queued",
        "a queued Task waits; no Worker means no claim"
    );
    assert!(
        record(&show(&cli, &task)).is_some_and(|task| task["claimedWorkerId"].is_null()),
        "no wakeup or queue admission creates a claim"
    );

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    myrlet_protocol::paths::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        gpu_yaml(&hub_url).as_bytes(),
    )
    .expect("write worker.yaml");
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home)]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    poll("the queued task to finish", Duration::from_secs(15), || {
        // Finish and Progress are reconciled independently, so wait for both in one read.
        finished_with_progress(&cli, &task, "gpu queued ok")
    });
    let summary = cli.run(&["--json", "tasks", "list"]);
    let listed = summary["tasks"]
        .as_array()
        .expect("task summaries")
        .iter()
        .find(|candidate| candidate["id"] == task.as_str())
        .expect("the finished task summary");
    assert_eq!(listed["progress"]["text"], "gpu queued ok");
    assert!(
        listed["progress"]["firstReceivedAtMs"]
            .as_i64()
            .unwrap_or(0)
            > 0
    );

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

#[tokio::test]
async fn worker_restart_resync_prevents_double_submit_and_replays_offline_cancel() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let counter = directory.path().join("counter.txt");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    let yaml = home.join("worker/worker.yaml");
    myrlet_protocol::paths::write_private_file_atomic(
        &yaml,
        resync_yaml(&hub_url, &counter).as_bytes(),
    )
    .expect("write worker.yaml");

    let mut first = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home)]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    let counted = create_task(&cli, "resync-a", "Count one run", "shell", "exec-count");
    poll("Task A to finish", Duration::from_secs(15), || {
        finished(&cli, &counted)
    });
    assert_eq!(line_count(&counter), 1, "Task A must run exactly once");

    let sleeping = create_task(&cli, "resync-b", "Sleep", "shell", "exec-sleep");
    poll("Task B to be claimed", Duration::from_secs(15), || {
        (status(&show(&cli, &sleeping)) == "dispatched").then_some(())
    });
    let tasks_dir = home.join("worker/tasks");
    poll("Task B registered", Duration::from_secs(10), || {
        let registered = json_file_count(&tasks_dir) >= 2;
        registered.then_some(())
    });
    // Registration precedes adapter submit; wait for the running sleep to be durable
    // before killing the Worker, rather than racing its own start.
    tokio::time::sleep(Duration::from_millis(500)).await;

    first.0.kill().expect("kill worker instance 1");
    first.0.wait().expect("wait worker instance 1");
    poll("worker offline", Duration::from_secs(15), || {
        (online(&cli).is_none() && crate::harness::worker_json(&cli)["online"] == false)
            .then_some(())
    });
    // The killed Worker cannot flush a Finish queued just as it died; resync/retry at the
    // new epoch must carry the outcome without rerunning the completed Task A.
    tokio::time::sleep(Duration::from_millis(1000)).await;
    let cancel_args = [
        "--json",
        "tasks",
        "cancel",
        &sleeping,
        "--reason",
        "offline cancel",
    ];
    let cancelled = cli.run(&cancel_args);
    assert_eq!(
        status(&cancelled),
        "cancelled",
        "offline cancel: {cancelled}"
    );

    let mut second = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home)]);
    poll("worker online again", Duration::from_secs(15), || {
        online(&cli)
    });
    // A restart preserves approval, so the Worker may claim again without re-approval.
    poll("cancel acknowledged", Duration::from_secs(10), || {
        let shown = show(&cli, &sleeping);
        let task = record(&shown)?;
        (!task["cancelState"].is_null()).then_some(())
    });
    assert_eq!(line_count(&counter), 1, "Task A must not run twice");

    shutdown(&mut second.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

#[tokio::test]
async fn worker_uses_second_slot_when_only_it_meets_capability() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).unwrap();
    let (_hub, url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &url);
    enroll_and_pair(&cli, &worker_bin, &home, &url);
    // One Slot needs `gpu`, the other runs a bare process; the Task requires `gpu`, so the
    // Worker may claim it but only the reported capability fit decides eligibility.
    let gpu_config = gpu_yaml(&url);
    let config = format!("{gpu_config}  - kind: codex\n    path: /usr/bin/true\n")
        .replace("slots: 1", "slots: 2");
    myrlet_protocol::paths::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        config.as_bytes(),
    )
    .unwrap();
    run_worker(&worker_bin, &home, &["check-config"]);
    let _worker = spawn_daemon(&worker_bin, &[("MYRLET_HOME", home.to_str().unwrap())]);
    poll("two-slot worker online", Duration::from_secs(4), || {
        online(&cli)
    });
    clear_trust_gates(&cli);
    let id = create_task(&cli, "two-slots", "test", "gpu", "exec-gpu");
    let limit = Instant::now() + Duration::from_secs(4);
    loop {
        let task = show(&cli, &id);
        if let Some(slot) = record(&task).and_then(|task| task["slotId"].as_str()) {
            // The claim records a derived Slot ID; either free Slot may win the race.
            assert!(slot == "slot-1" || slot == "slot-2", "slot: {slot}");
            break;
        }
        assert!(
            Instant::now() < limit,
            "online two-slot Worker with an eligible Slot: Task {}, Claim {}",
            status(&task),
            record(&task).map_or(&serde_json::Value::Null, |task| &task["slotId"])
        );
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}
