//! Dispatch and restart scenarios: a queued Task waits for a Worker that reports the
//! required capability, a restart replays without a duplicate submission, and a Task's soft
//! `preferredExecutorKind` selects the reported kind.

use std::time::Duration;

use crate::fixtures::{
    bare_yaml, claimed, clear_trust_gates, create_task, finished, finished_with_progress,
    gpu_two_executor_yaml, gpu_yaml, line_count, resync_yaml, shell_quote as shell_quote_path,
    show, show_status, status, submit_task, submit_task_preferring, write_worker_yaml,
};
/// Negative wait: an incompatible or absent Worker must not claim in this window. It never
/// decides ordering; a positive event is observed before the subsequent assertion.
const NO_MATCH_WINDOW: Duration = Duration::from_millis(500);

use crate::harness::{
    binaries, cli, enroll_and_pair, online, poll, record, register_capability,
    registered_task_count, run_cli_once, shutdown, spawn_daemon, start_hub, worker_json,
    write_script, ProxyEvent, WorkerProxy, SHARED_BOUNDARY,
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
    write_worker_yaml(&home, &bare_yaml(&hub_url));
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
    write_worker_yaml(&home, &gpu_yaml(&hub_url, &cli_bin, &home));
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

fn group_alive(pgid: i32) -> bool {
    // SAFETY: signal 0 only probes process-group existence.
    let result = unsafe { libc::kill(-pgid, 0) };
    result == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
}

struct GroupGuard(Vec<i32>);

impl Drop for GroupGuard {
    fn drop(&mut self) {
        for pgid in &self.0 {
            if *pgid > 0 && group_alive(*pgid) {
                // SAFETY: negative pid targets an isolated execution group this test created.
                unsafe {
                    libc::kill(-*pgid, libc::SIGKILL);
                }
            }
        }
    }
}

/// Three pending cancellations across a real reconnect gap: the first reconnect session
/// delivers only one `task.cancel` frame before its Worker transport is dropped, then the
/// Worker reconnects with all three retained IDs and the Hub replays the unacknowledged
/// cancellations. The old session must be superseded rather than admitted, every real
/// execution must terminate exactly once, and the Hub must not fabricate a Finish.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn worker_reconnect_replays_three_offline_cancellations_across_a_transport_drop() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let starts = directory.path().join("starts.log");
    let terms = directory.path().join("terms.log");
    let script = write_script(
        directory.path(),
        "cancel-replay.sh",
        &format!(
            "#!/bin/sh\n\
             task=\"\"\n\
             while IFS= read -r line; do\n\
               case \"$line\" in\n\
                 'Run myrlet context '*) task=\"${{line#Run myrlet context }}\"; task=\"${{task%.}}\" ;;\n\
               esac\n\
             done\n\
             trap 'printf \"%s\\n\" \"$task\" >> {terms}; exit 0' TERM INT HUP\n\
             printf '%s\\n' \"$task\" >> {starts}\n\
             while :; do sleep 0.05; done\n",
            starts = starts.display(),
            terms = terms.display(),
        ),
    );

    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    let mut proxy = WorkerProxy::start(&hub_url).await;
    register_capability(&cli, "shell");

    // Pair and connect the Worker through the proxy while the operator CLI keeps using the
    // Hub directly. Ordinary HTTP is piped through untouched; WSS frames are observable.
    enroll_and_pair(&cli, &worker_bin, &home, &proxy.url);
    write_worker_yaml(
        &home,
        &format!(
            "hub: '{}'\nshutdownTimeoutMs: 5000\nslots: 3\ncapabilities: [shell]\n\
             executors:\n  - kind: process\n    path: '{}'\n",
            proxy.url,
            script.display()
        ),
    );

    let mut first = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);
    assert!(
        matches!(proxy.next_event().await, ProxyEvent::Welcome(_)),
        "the initial session completed its welcome"
    );

    let tasks = [
        submit_task(&cli, "replay-a", "Replay A", "resilience", "shell", None),
        submit_task(&cli, "replay-b", "Replay B", "resilience", "shell", None),
        submit_task(&cli, "replay-c", "Replay C", "resilience", "shell", None),
    ];
    poll("three Tasks started", Duration::from_secs(20), || {
        let started = started_tasks(&starts);
        (started.len() == 3 && tasks.iter().all(|id| started.iter().any(|line| line == id)))
            .then_some(())
    });
    let pgids = poll("execution refs recorded", Duration::from_secs(10), || {
        let mut pgids = Vec::new();
        for id in &tasks {
            let bytes = std::fs::read(home.join("worker/tasks").join(id).join("task.json")).ok()?;
            let local: serde_json::Value = serde_json::from_slice(&bytes).ok()?;
            let pgid = local["executionRef"]
                .as_str()?
                .split(':')
                .nth(2)?
                .parse::<i32>()
                .ok()?;
            pgids.push(pgid);
        }
        Some(pgids)
    });
    let _groups = GroupGuard(pgids.clone());
    for pgid in &pgids {
        assert!(group_alive(*pgid), "process group {pgid} is alive");
    }

    // Kill the Worker transport without draining the executions, then cancel all three while
    // the Worker is offline. Every cancellation is pending at the Hub.
    first.0.kill().expect("kill worker");
    first.0.wait().expect("wait worker");
    poll("worker offline", Duration::from_secs(15), || {
        (online(&cli).is_none() && worker_json(&cli)["online"] == false).then_some(())
    });
    for (index, id) in tasks.iter().enumerate() {
        let cancelled = cli.run(&[
            "--json",
            "cancel",
            id,
            "--reason",
            &format!("offline replay {index}"),
        ]);
        assert_eq!(status(&cancelled), "cancelled", "cancel {id}: {cancelled}");
        let shown = show(&cli, id);
        let task = record(&shown).expect("task record");
        assert_eq!(task["status"], "cancelled");
        assert!(
            task["cancelState"].is_null(),
            "the offline cancellation is pending: {shown}"
        );
    }

    proxy.arm_drop_after_first_cancel();
    let mut second = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);

    let mut dropped_connection = None;
    let mut replay_connection = None;
    let mut dropped_after_cancel = false;
    let mut old_session_closed = false;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    while !(dropped_connection.is_some()
        && replay_connection.is_some()
        && dropped_after_cancel
        && old_session_closed)
    {
        let event = tokio::time::timeout_at(deadline, proxy.next_event())
            .await
            .expect("reconnect and replay events");
        match event {
            ProxyEvent::Welcome(id) => {
                if dropped_connection.is_none() {
                    dropped_connection = Some(id);
                } else if replay_connection.is_none() {
                    replay_connection = Some(id);
                }
            }
            ProxyEvent::DroppedAfterCancel(id) => {
                assert_eq!(Some(&id), dropped_connection.as_ref());
                dropped_after_cancel = true;
            }
            ProxyEvent::OldSessionClosed(id) => {
                if Some(&id) == dropped_connection.as_ref() {
                    old_session_closed = true;
                }
            }
        }
    }
    let dropped_connection = dropped_connection.expect("dropped session");
    let replay_connection = replay_connection.expect("replay session");
    assert_ne!(dropped_connection, replay_connection);

    poll(
        "worker online after replay",
        Duration::from_secs(15),
        || online(&cli),
    );
    poll(
        "three cancellations acknowledged",
        Duration::from_secs(20),
        || {
            tasks
                .iter()
                .all(|id| {
                    let shown = show(&cli, id);
                    let Some(task) = record(&shown) else {
                        return false;
                    };
                    task["status"] == "cancelled" && task["cancelState"] == "confirmed"
                })
                .then_some(())
        },
    );

    for id in &tasks {
        let shown = show(&cli, id);
        let task = record(&shown).expect("task record");
        assert_eq!(task["status"], "cancelled", "{shown}");
        assert_eq!(task["cancelState"], "confirmed", "{shown}");
        assert!(
            task["finishedAtMs"].is_null(),
            "no fabricated Finish after cancellation: {shown}"
        );
        assert!(
            task["terminalAtMs"].is_i64(),
            "the cancelled Task is terminal: {shown}"
        );
    }
    for pgid in &pgids {
        assert!(!group_alive(*pgid), "process group {pgid} must be gone");
    }

    // The old session is not admitted: once the replacement session is current, the old
    // connection token is rejected as stale.
    let binding: serde_json::Value = serde_json::from_slice(
        &std::fs::read(home.join("worker/credentials.json")).expect("worker credentials"),
    )
    .expect("credentials json");
    let credential = binding["credentials"]["credential"]
        .as_str()
        .expect("worker credential");
    let stale = reqwest::Client::new()
        .post(format!("{hub_url}/v1/worker/claim"))
        .bearer_auth(credential)
        .header("Myrlet-Connection-Id", &dropped_connection)
        .json(&serde_json::json!({ "taskId": tasks[0], "slotId": "slot-1" }))
        .send()
        .await
        .expect("stale claim request");
    assert_eq!(stale.status().as_u16(), 409);
    let stale_body: serde_json::Value = stale.json().await.expect("stale body");
    assert_eq!(
        stale_body["error"], "StaleWrite",
        "the old session must not be admitted: {stale_body}"
    );

    let started = started_tasks(&starts);
    let terminated = started_tasks(&terms);
    assert_eq!(started.len(), 3, "no duplicate execution: {started:?}");
    assert_eq!(
        terminated.len(),
        3,
        "one effective termination per Task: {terminated:?}"
    );
    for id in &tasks {
        assert_eq!(
            started.iter().filter(|line| *line == id).count(),
            1,
            "Task {id} started once"
        );
        assert_eq!(
            terminated.iter().filter(|line| *line == id).count(),
            1,
            "Task {id} terminated once"
        );
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(
        proxy.try_next_event().is_none(),
        "no extra reconnect or session admission"
    );
    let listed = cli.run(&["--json", "list", "tasks"]);
    assert_eq!(
        listed["tasks"].as_array().map(|tasks| tasks.len()),
        Some(3),
        "no new submission: {listed}"
    );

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
    write_worker_yaml(&home, &gpu_two_executor_yaml(&url, &sleep_script));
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
    write_worker_yaml(
        &home,
        &priority_worker_yaml(&hub_url, &start_log, &release_dir),
    );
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
