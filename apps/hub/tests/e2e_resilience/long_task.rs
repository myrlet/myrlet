//! Long-task scenarios: a silent Task still finishes with its own Result, a configured
//! >2h timeout is honoured, and a transport outage replays Result and Finish exactly once.

use std::time::Duration;

use crate::fixtures::write_worker_yaml;
use crate::fixtures::{
    claimed, clear_trust_gates, create_task, create_task_with_timeout, finished_with_result,
    line_count, show, show_status, silent_long_yaml,
};
use crate::harness::{
    binaries, cli, enroll_and_pair, hub_url, online, poll, record, register_capability, shutdown,
    spawn_daemon, start_hub, start_hub_on_port, start_hub_retrying, SHARED_BOUNDARY,
};

/// Result every silent long-task executor writes.
const RESULT: &str = "# Long task result\n\nNo progress was ever written.\n";

/// A silent long task that writes no Progress still finishes, and its own Result reaches
/// the Hub through the real Worker/Hub entry points.
#[tokio::test]
async fn a_silent_long_task_without_progress_finishes_with_its_own_result() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let launches = directory.path().join("launches.txt");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    register_capability(&cli, "shell");

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    write_worker_yaml(
        &home,
        &silent_long_yaml(&hub_url, &launches, &cli_bin, &home, "sleep 2"),
    );
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    let task = create_task(&cli, "long-silent", "Silent long task", "shell");
    poll(
        "the silent task to finish with its Result",
        Duration::from_secs(30),
        || finished_with_result(&cli, &task, RESULT),
    );
    let shown = show(&cli, &task);
    assert_eq!(
        record(&shown).expect("task record")["status"],
        "finished",
        "task: {shown}"
    );
    let summary = cli.run(&["--json", "list", "tasks"]);
    let listed = summary["tasks"]
        .as_array()
        .expect("task summaries")
        .iter()
        .find(|candidate| candidate["id"] == task.as_str())
        .expect("the finished task summary");
    // No Progress was ever written, so the Round aggregate reports zero known steps and
    // default usage is unknown rather than zero.
    assert_eq!(listed["rounds"]["knownSteps"], 0, "{listed}");
    assert_eq!(listed["rounds"]["completedSteps"], 0, "{listed}");
    assert_eq!(listed["rounds"]["observed"], 1, "{listed}");
    assert_eq!(listed["rounds"]["settled"], 1, "{listed}");
    assert!(listed["rounds"]["usage"].is_null(), "{listed}");
    assert_eq!(
        record(&shown).expect("task record")["deliverable"]["result"]["markdown"],
        "# Long task result\n\nNo progress was ever written.\n"
    );
    assert_eq!(
        line_count(&launches),
        1,
        "the long task launched exactly once"
    );

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

/// A Task configured with a >2h execution timeout must behave exactly like any other long
/// task for its whole logical lifetime: it stays claimed and running after claiming, writes
/// no Progress, then naturally writes its Result and finishes. This is a fast integration
/// exercise of the configured-bound path, not a real two-hour wall-clock run.
#[tokio::test]
async fn a_task_configured_for_more_than_two_hours_is_not_timed_out_early() {
    const TWO_HOURS_10_MINUTES: u64 = 7_800;

    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let launches = directory.path().join("launches.txt");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    register_capability(&cli, "shell");

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    write_worker_yaml(
        &home,
        &silent_long_yaml(&hub_url, &launches, &cli_bin, &home, "sleep 2"),
    );
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    let task =
        create_task_with_timeout(&cli, "long-2h", "Two-hour long task", TWO_HOURS_10_MINUTES);
    // Claimed and running: the Task must not be finished by any timeout sweep.
    poll(
        "the long task to be running",
        Duration::from_secs(15),
        || (show_status(&show(&cli, &task)) == "running").then_some(()),
    );
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        show_status(&show(&cli, &task)),
        "running",
        "a >2h timeout must not be shortened by any intermediate fence"
    );

    poll(
        "the long task to finish with its Result",
        Duration::from_secs(30),
        || finished_with_result(&cli, &task, RESULT),
    );
    let shown = show(&cli, &task);
    assert_eq!(record(&shown).expect("task record")["status"], "finished");
    assert_eq!(
        record(&shown).expect("task record")["deliverable"]["result"]["markdown"],
        "# Long task result\n\nNo progress was ever written.\n"
    );
    assert_eq!(line_count(&launches), 1, "exactly one launch");

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

/// Opt-in real-duration exercise of the same path. Ignored by default; run explicitly:
///
/// ```text
/// MYRLET_LONG_TASK_SECONDS=7500 cargo test -p hub \
///     --test e2e_resilience_test a_real_duration_long_task -- --ignored --nocapture
/// ```
///
/// This is the only test that consumes real wall-clock time; the default suite proves the
/// lifecycle with short scripts instead.
#[tokio::test]
#[ignore = "real wall-clock duration; opt in with MYRLET_LONG_TASK_SECONDS"]
async fn a_real_duration_long_task_runs_and_finishes_once() {
    let seconds: u64 = std::env::var("MYRLET_LONG_TASK_SECONDS")
        .ok()
        .and_then(|value| value.parse().ok())
        .expect("set MYRLET_LONG_TASK_SECONDS to the real duration to exercise");

    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let launches = directory.path().join("launches.txt");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    register_capability(&cli, "shell");

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    // The YAML sleep is the real duration; the Task timeout stays comfortably above it.
    let yaml = silent_long_yaml(
        &hub_url,
        &launches,
        &cli_bin,
        &home,
        &format!("sleep {seconds}"),
    );
    write_worker_yaml(&home, &yaml);
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    let timeout = seconds + 600;
    let task = create_task_with_timeout(&cli, "real-long", "Real long task", timeout);
    let started = std::time::Instant::now();
    poll(
        "the real long task to finish with its Result",
        Duration::from_secs(seconds + 120),
        || finished_with_result(&cli, &task, RESULT),
    );
    let shown = show(&cli, &task);
    assert!(
        started.elapsed() >= Duration::from_secs(seconds),
        "the harness really ran for its full duration"
    );
    assert_eq!(
        record(&shown).expect("task record")["deliverable"]["result"]["markdown"],
        "# Long task result\n\nNo progress was ever written.\n"
    );
    assert!(record(&shown).expect("task record")["status"] == "finished");
    assert_eq!(line_count(&launches), 1);

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

/// The Hub is lost while a silent long task runs and exits. On reconnect the Worker replays
/// the durable ordered lifecycle reports (one Round, Result and Finish), and the task is
/// never launched a second time.
#[tokio::test]
async fn transport_disconnect_across_process_exit_replays_result_and_finish_once() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    protocol::ensure_private_dir(&home).expect("create home");
    let launches = directory.path().join("launches.txt");
    let (mut hub_guard, port) = start_hub_retrying(&hub_bin, &home).await;
    let hub_url = hub_url(port);
    let cli = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    register_capability(&cli, "shell");

    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    let hold = home.join("hold");
    std::fs::write(&hold, b"").expect("hold the harness until the Hub stops");
    let yaml = silent_long_yaml(
        &hub_url,
        &launches,
        &cli_bin,
        &home,
        "while [ -f 'HOME_PATH/hold' ]; do sleep 0.05; done",
    );
    write_worker_yaml(&home, &yaml);
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home), SHARED_BOUNDARY]);
    poll("worker online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    let task = create_task(&cli, "long-outage", "Long task across outage", "shell");
    poll("the task to be claimed", Duration::from_secs(15), || {
        claimed(&cli, &task).then_some(())
    });
    poll("the task to launch once", Duration::from_secs(10), || {
        (line_count(&launches) == 1).then_some(())
    });

    // Take the Hub away while the Harness is still running, and keep it away past the
    // Harness' own exit so the Finish and Result can only arrive after a reconnect.
    hub_guard.0.kill().expect("stop the hub");
    hub_guard.0.wait().expect("wait for the stopped hub");
    std::fs::remove_file(hold).expect("release the harness");
    let local = home.join("worker/tasks").join(&task).join("task.json");
    poll("offline Finish pending", Duration::from_secs(15), || {
        let state: serde_json::Value = serde_json::from_slice(&std::fs::read(&local).ok()?).ok()?;
        (state["finish"] == "pending").then_some(())
    });
    assert_eq!(
        line_count(&launches),
        1,
        "the transport loss must not relaunch the task"
    );

    hub_guard = start_hub_on_port(&hub_bin, &home, port).await;
    poll("worker online again", Duration::from_secs(20), || {
        online(&cli)
    });
    poll(
        "the replayed result and finish",
        Duration::from_secs(20),
        || finished_with_result(&cli, &task, RESULT),
    );
    let shown = show(&cli, &task);
    assert_eq!(
        record(&shown).expect("task record")["deliverable"]["result"]["markdown"],
        "# Long task result\n\nNo progress was ever written.\n",
        "the new epoch replayed the Result: {shown}"
    );
    assert_eq!(
        line_count(&launches),
        1,
        "exactly one launch across the disconnect"
    );

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}
