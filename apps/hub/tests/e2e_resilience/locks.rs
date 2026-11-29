//! Single-instance scenarios: a second Hub, daemon Worker, or `worker pair` on one
//! `MYRLET_HOME` fails closed naming the holder, and the kernel frees the lock on kill.

use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use crate::harness::{
    binaries, cli, enroll_and_pair, free_port, hub_url, poll, shutdown, spawn_daemon, start_hub,
    start_hub_on_port, ADMIN_TOKEN,
};

/// Wait until the lock file records `pid`, which that process writes when it acquires.
fn await_lock_holder(lock: &Path, pid: u32) {
    poll(
        "the first process to record its lock",
        Duration::from_secs(5),
        || {
            std::fs::read_to_string(lock)
                .ok()
                .and_then(|text| text.trim().parse::<u32>().ok())
                .filter(|holder| *holder == pid)
                .map(|_| ())
        },
    );
}

/// Run a process with captured stderr, requiring a bounded non-zero exit, and return it.
fn run_expecting_failure(
    bin: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    limit: Duration,
) -> String {
    let mut child = Command::new(bin)
        .args(args)
        .envs(envs.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn failing process");
    let status = wait_bounded(&mut child, limit);
    let output = child
        .wait_with_output()
        .expect("collect the failed process output");
    assert!(
        !status.success(),
        "{bin:?} {args:?} must exit non-zero, got {status}"
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

/// Wait up to `limit` for `child` to exit; kill it and fail when it outlives its bound.
fn wait_bounded(child: &mut Child, limit: Duration) -> ExitStatus {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().expect("poll the child") {
            return status;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!("process {} did not exit within {limit:?}", child.id());
}

/// Assert `stderr` names the lock file and the holder PID in one lock-held message.
fn assert_names_holder(stderr: &str, lock_name: &str, pid: u32) {
    assert!(
        stderr.contains(lock_name),
        "stderr must name {lock_name}:\n{stderr}"
    );
    assert!(
        stderr.contains(&format!("(pid {pid})")),
        "stderr must name the holder pid {pid}:\n{stderr}"
    );
}

#[tokio::test]
async fn second_hub_on_one_home_fails_naming_the_holder() {
    let (hub_bin, _worker_bin, _cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, _hub_url) = start_hub(&hub_bin, &home).await;
    let env_home = home.to_str().expect("utf-8 home");
    await_lock_holder(&home.join("hub/hub.lock"), hub_guard.0.id());

    let bind = format!("127.0.0.1:{}", free_port());
    let stderr = run_expecting_failure(
        &hub_bin,
        &[],
        &[
            ("MYRLET_HOME", env_home),
            ("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN),
            ("MYRLET_HUB_BIND", bind.as_str()),
        ],
        Duration::from_secs(5),
    );
    assert_names_holder(&stderr, "hub.lock", hub_guard.0.id());
    shutdown(&mut hub_guard.0, "hub");
}

#[tokio::test]
async fn second_worker_daemon_on_one_home_fails_naming_the_holder() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    std::fs::write(
        home.join("worker/worker.yaml"),
        format!("hubUrl: '{hub_url}'\nslots: []\n"),
    )
    .expect("write worker.yaml");

    // The second daemon must lose the lock before it ever reads `worker.yaml`; the first
    // only needs the lock, so the test does not wait for a Hub connection.
    let mut first = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home)]);
    await_lock_holder(&home.join("worker/worker.lock"), first.0.id());

    let stderr = run_expecting_failure(
        &worker_bin,
        &[],
        &[("MYRLET_HOME", env_home)],
        Duration::from_secs(5),
    );
    assert_names_holder(&stderr, "worker.lock", first.0.id());
    let _ = first.0.kill();
    let _ = first.0.wait();
    shutdown(&mut hub_guard.0, "hub");
}

#[tokio::test]
async fn worker_pair_while_the_daemon_runs_fails_naming_the_holder() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");
    std::fs::write(
        home.join("worker/worker.yaml"),
        format!("hubUrl: '{hub_url}'\nslots: []\n"),
    )
    .expect("write worker.yaml");

    let mut daemon = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home)]);
    await_lock_holder(&home.join("worker/worker.lock"), daemon.0.id());

    let enrolled = cli.run(&["--json", "workers", "enroll"]);
    let code = enrolled["enrollmentCode"]
        .as_str()
        .expect("enrollment code")
        .to_owned();
    let stderr = run_expecting_failure(
        &worker_bin,
        &["pair", "--hub-url", &hub_url, "--code", &code],
        &[("MYRLET_HOME", env_home)],
        Duration::from_secs(5),
    );
    assert_names_holder(&stderr, "worker.lock", daemon.0.id());
    let _ = daemon.0.kill();
    let _ = daemon.0.wait();
    shutdown(&mut hub_guard.0, "hub");
}

#[tokio::test]
async fn sigkill_frees_the_hub_lock_for_a_new_hub() {
    let (hub_bin, _worker_bin, _cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let port = free_port();
    let mut first = start_hub_on_port(&hub_bin, &home, port).await;
    await_lock_holder(&home.join("hub/hub.lock"), first.0.id());

    let killed = Command::new("/bin/kill")
        .args(["-KILL", &first.0.id().to_string()])
        .status()
        .expect("kill -KILL");
    assert!(killed.success(), "SIGKILL the first hub");
    first.0.wait().expect("reap the killed hub");

    // The kernel released the flock on exit, so a fresh Hub on the same home and port is
    // healthy again rather than failing closed on a stale lock file.
    let mut second = start_hub_on_port(&hub_bin, &home, port).await;
    let health = format!("{}/v1/health", hub_url(port));
    let healthy = reqwest::Client::new()
        .get(&health)
        .send()
        .await
        .is_ok_and(|response| response.status().is_success());
    assert!(healthy, "the new hub must answer /v1/health");
    shutdown(&mut second.0, "hub");
}
