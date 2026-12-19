//! Dispatch and restart scenarios: a queued Task waits for a Worker that reports the
//! required capability, a restart replays without a duplicate submission, and a Task's soft
//! `preferredExecutorKind` selects the reported kind.

use std::time::Duration;

use crate::fixtures::{
    bare_yaml, claimed, clear_trust_gates, create_task, finished, finished_with_progress,
    gpu_two_executor_yaml, gpu_yaml, line_count, resync_yaml, show, show_status, status,
    submit_task_preferring,
};
/// Negative wait: an incompatible or absent Worker must not claim in this window. It never
/// decides ordering; a positive event is observed before the subsequent assertion.
const NO_MATCH_WINDOW: Duration = Duration::from_millis(500);

use crate::harness::{
    binaries, cli, enroll_and_pair, online, poll, record, register_capability,
    registered_task_count, run_cli_once, shutdown, spawn_daemon, start_hub, write_script,
    SHARED_BOUNDARY,
};

#[tokio::test]
async fn a_queued_task_waits_for_a_compatible_worker_to_claim_it() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    register_capability(&cli, "gpu");

    // Submission authorizes the Task; with no Worker online it simply stays queued.
    let task = create_task(&cli, "queue-create", "Queued GPU work", "gpu");
    assert_eq!(show_status(&show(&cli, &task)), "queued");
    tokio::time::sleep(NO_MATCH_WINDOW).await;
    assert_eq!(
        show_status(&show(&cli, &task)),
        "queued",
        "a queued Task waits; no Worker means no claim"
    );
    assert!(
        record(&show(&cli, &task)).is_some_and(|task| task["claimedWorkerId"].is_null()),
        "no wakeup or queue admission creates a claim"
    );

    // A Worker that reports no `gpu` cannot run it: it connects and stays approved, but the
    // Task remains queued because capability fit is a hard constraint.
    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        bare_yaml(&hub_url).as_bytes(),
    )
    .expect("write worker.yaml");
    let mut bare_worker = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("worker without gpu online", Duration::from_secs(10), || {
        online(&cli)
    });
    clear_trust_gates(&cli);
    tokio::time::sleep(NO_MATCH_WINDOW).await;
    assert_eq!(
        show_status(&show(&cli, &task)),
        "queued",
        "a Worker that does not report the required capability claims nothing"
    );
    shutdown(&mut bare_worker.0, "worker");

    // The same identity reconfigured with `gpu` reconnects and claims the Task.
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        gpu_yaml(&hub_url, &cli_bin, &home).as_bytes(),
    )
    .expect("write worker.yaml");
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("gpu worker online", Duration::from_secs(10), || {
        online(&cli)
    });

    // Finish and Progress are reconciled independently, so wait for both facts. The derived
    // Round aggregate replaces the removed Task-level progress summary.
    let summary = poll("the queued task to finish", Duration::from_secs(15), || {
        finished_with_progress(&cli, &task, "gpu queued ok")
    });
    let rounds = &summary["rounds"];
    assert_eq!(rounds["observed"], 1, "{summary}");
    assert_eq!(rounds["settled"], 1, "{summary}");
    assert_eq!(rounds["completedSteps"], 1, "{summary}");
    assert_eq!(rounds["knownSteps"], 1, "{summary}");

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

#[tokio::test]
async fn worker_restart_resync_prevents_double_submit_and_replays_offline_cancel() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let counter = directory.path().join("counter.txt");
    let pi_started = directory.path().join("pi-started");
    let sleep_script = write_script(
        directory.path(),
        "sleep.sh",
        &format!(
            "#!/bin/sh\ntouch '{}'\nexec sleep 30\n",
            pi_started.display()
        ),
    );
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    register_capability(&cli, "shell");

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    let yaml = home.join("worker/worker.yaml");
    protocol::write_private_file_atomic(
        &yaml,
        resync_yaml(&hub_url, &counter, &sleep_script).as_bytes(),
    )
    .expect("write worker.yaml");

    let mut first = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    let counted = create_task(&cli, "resync-a", "Count one run", "shell");
    poll("Task A to finish", Duration::from_secs(15), || {
        finished(&cli, &counted)
    });
    assert_eq!(line_count(&counter), 1, "Task A must run exactly once");

    // Task B soft-prefers the long-running `pi` Executor so it still holds its claim when the
    // Worker is killed; capabilities and Slots are Worker-level, so no Slot is pinned.
    let sleeping = submit_task_preferring(&cli, "resync-b", "Sleep", "shell", "pi");
    poll("Task B to be claimed", Duration::from_secs(15), || {
        claimed(&cli, &sleeping).then_some(())
    });
    let tasks_dir = home.join("worker/tasks");
    poll("Task B registered", Duration::from_secs(10), || {
        let registered = registered_task_count(&tasks_dir) >= 2;
        registered.then_some(())
    });
    // Wait for the preferred Executor to actually start before killing the Worker, rather
    // than racing its adapter's own startup with a fixed delay.
    poll(
        "the preferred executor to start",
        Duration::from_secs(10),
        || pi_started.exists().then_some(()),
    );

    first.0.kill().expect("kill worker instance 1");
    first.0.wait().expect("wait worker instance 1");
    poll("worker offline", Duration::from_secs(15), || {
        (online(&cli).is_none() && crate::harness::worker_json(&cli)["online"] == false)
            .then_some(())
    });
    // The killed Worker cannot flush a Finish queued just as it died; resync/retry on the
    // reconnect must carry the outcome without rerunning the completed Task A. The offline
    // observation above is the positive event; no fixed pause is needed before cancelling.
    let cancel_args = ["--json", "cancel", &sleeping, "--reason", "offline cancel"];
    let cancelled = cli.run(&cancel_args);
    assert_eq!(
        status(&cancelled),
        "cancelled",
        "offline cancel: {cancelled}"
    );

    let mut second = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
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
async fn a_task_preferring_the_non_default_executor_runs_on_that_kind() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    protocol::ensure_private_dir(&home).unwrap();
    let (mut hub_guard, url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &url);
    register_capability(&cli, "gpu");
    enroll_and_pair(&cli, &worker_bin, &home, &url);
    // `process` is the default (first) Executor; the Task soft-prefers `pi`, which the Worker
    // also reports, so the Hub resolves `pi` for the claim without blocking it.
    let sleep_script = write_script(dir.path(), "sleep.sh", "#!/bin/sh\nexec sleep 30\n");
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        gpu_two_executor_yaml(&url, &sleep_script).as_bytes(),
    )
    .unwrap();
    run_cli_once(&cli_bin, &home, &["check", "config"]);
    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll(
        "two-executor worker online",
        Duration::from_secs(10),
        || online(&cli),
    );
    clear_trust_gates(&cli);

    let id = submit_task_preferring(&cli, "non-default-kind", "Prefer pi", "gpu", "pi");
    let kind = poll("the preferred-kind claim", Duration::from_secs(10), || {
        let shown = show(&cli, &id);
        let task = record(&shown)?;
        task["executorKind"].as_str().map(|kind| kind.to_owned())
    });
    assert_eq!(
        kind, "pi",
        "the soft preference selects the reported kind over the default"
    );

    // The `pi` Executor sleeps, so the Task is still running and can be cancelled cleanly.
    let cancelled = cli.run(&[
        "--json",
        "cancel",
        &id,
        "--reason",
        "stop preferred-kind task",
    ]);
    assert_eq!(status(&cancelled), "cancelled", "cancel: {cancelled}");
    // `cancel` returns once the Hub marks the Task cancelled, but the Worker only
    // learns about it over WSS. SIGTERM before the Worker has reported the cancellation
    // leaves a genuinely running execution that `drain` correctly waits on up to its
    // configured `shutdownTimeoutMs`, which exceeds the harness's 5s clean-exit bound.
    // Synchronize on the Worker-observed `cancelState` first, exactly as the offline-cancel
    // case above does.
    poll("cancel acknowledged", Duration::from_secs(10), || {
        let shown = show(&cli, &id);
        let task = record(&shown)?;
        (!task["cancelState"].is_null()).then_some(())
    });

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

/// Quote a path for a single-quoted shell word.
fn shell_quote_path(path: &std::path::Path) -> String {
    path.display().to_string().replace('\'', r"'\''")
}

/// A one-Slot Worker whose `process` Executor logs the Task ID it starts and then waits for a
/// per-Task release file, so the test controls when its Slot is released.
fn priority_worker_yaml(
    hub_url: &str,
    start_log: &std::path::Path,
    release_dir: &std::path::Path,
) -> String {
    let document = r#"hub: 'HUB_URL'
slots: 1
capabilities: [shell]
executors:
  - kind: process
    path: /bin/sh
    args:
      - -c
      - |
        task=""
        while IFS= read -r line; do
          case "$line" in
            'Run myrlet context '*) task="${line#Run myrlet context }"; task="${task%.}" ;;
          esac
        done
        printf '%s\n' "$task" >> 'START_LOG'
        while [ ! -e 'RELEASE_DIR/'"$task" ]; do sleep 0.02; done
"#;
    document
        .replace("HUB_URL", hub_url)
        .replace("START_LOG", &shell_quote_path(start_log))
        .replace("RELEASE_DIR", &shell_quote_path(release_dir))
}

fn submit_prioritized(
    cli: &crate::harness::Cli<'_>,
    key: &str,
    title: &str,
    capability: &str,
    priority: &str,
) -> String {
    let created = cli.run(&[
        "--json",
        "submit",
        "--idempotency-key",
        key,
        "--title",
        title,
        "--prompt",
        "resilience",
        "--capability",
        capability,
        "--priority",
        priority,
    ]);
    assert_eq!(status(&created), "queued", "submit {key}: {created}");
    created["id"].as_str().expect("id").to_owned()
}

fn started_tasks(log: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(log)
        .unwrap_or_default()
        .lines()
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
        .collect()
}

/// Regression for the slot-release priority inversion: with `low`, `normal`, and `high`
/// queued on an offline one-Slot Worker, the Worker must claim strictly `high` -> `normal`
/// -> `low` as each Slot is released, never letting a lower-priority wakeup jump ahead of a
/// higher-priority Task that was queued when the Slot was busy.
#[tokio::test]
async fn slot_release_claims_a_multi_priority_queue_high_then_normal_then_low() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    register_capability(&cli, "shell");

    let start_log = directory.path().join("starts.log");
    let release_dir = directory.path().join("release");
    protocol::ensure_private_dir(&release_dir).expect("release dir");

    // Arrival order is low, normal, high while no Worker is online.
    let low = submit_prioritized(&cli, "slot-low", "Low", "shell", "low");
    let normal = submit_prioritized(&cli, "slot-normal", "Normal", "shell", "normal");
    let high = submit_prioritized(&cli, "slot-high", "High", "shell", "high");
    for id in [&low, &normal, &high] {
        assert_eq!(show_status(&show(&cli, id)), "queued");
    }

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        priority_worker_yaml(&hub_url, &start_log, &release_dir).as_bytes(),
    )
    .expect("write worker.yaml");
    run_cli_once(&cli_bin, &home, &["check", "config"]);
    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll("priority worker online", Duration::from_secs(10), || {
        online(&cli)
    });
    clear_trust_gates(&cli);

    // The free Slot claims the highest-priority Task first.
    poll(
        "high starts on the one Slot",
        Duration::from_secs(15),
        || (started_tasks(&start_log) == vec![high.clone()]).then_some(()),
    );
    assert_eq!(show_status(&show(&cli, &normal)), "queued");
    assert_eq!(show_status(&show(&cli, &low)), "queued");

    // Keep the Slot busy across several wakeup passes. A busy Worker must not accept a
    // lower-priority hint; both lower-priority Tasks stay queued.
    tokio::time::sleep(Duration::from_millis(1_500)).await;
    assert_eq!(started_tasks(&start_log), vec![high.clone()]);

    // Interleaved release: freeing high must claim normal, the head of the claim order,
    // before low even though low was also queued while the Slot was busy.
    protocol::write_private_file_atomic(&release_dir.join(&high), b"release")
        .expect("release high");
    poll(
        "normal starts after high releases the Slot",
        Duration::from_secs(15),
        || (started_tasks(&start_log).len() >= 2).then_some(()),
    );
    assert_eq!(
        started_tasks(&start_log),
        vec![high.clone(), normal.clone()]
    );
    assert_eq!(show_status(&show(&cli, &low)), "queued");

    protocol::write_private_file_atomic(&release_dir.join(&normal), b"release")
        .expect("release normal");
    poll(
        "low starts after normal releases the Slot",
        Duration::from_secs(15),
        || (started_tasks(&start_log).len() >= 3).then_some(()),
    );
    protocol::write_private_file_atomic(&release_dir.join(&low), b"release").expect("release low");

    assert_eq!(
        started_tasks(&start_log),
        vec![high.clone(), normal.clone(), low.clone()],
        "claims must follow the Hub's authoritative priority order"
    );
    poll("all priority Tasks finish", Duration::from_secs(15), || {
        [&low, &normal, &high]
            .iter()
            .all(|id| finished(&cli, id).is_some())
            .then_some(())
    });

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}
