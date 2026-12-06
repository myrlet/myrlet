//! Single-instance locks across real `hub`, `worker`, and `myrlet` processes.
//!
//! A second process on the same `MYRLET_HOME` must exit non-zero naming the holder PID,
//! `worker pair` must refuse while a Worker runs, and the kernel must release the lock
//! after the holder is `SIGKILL`-ed so a fresh process starts. Process helpers come from
//! the shared harness; only lock-specific assertions live here.

use std::path::Path;
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

use crate::harness::{
    binaries, cli, enroll_and_pair, free_port, hub_url, spawn_daemon, start_hub_on_port,
    ADMIN_TOKEN, SHARED_BOUNDARY,
};

/// Run a command to completion with captured output.
fn run(bin: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(bin);
    command.args(args).stdin(Stdio::null());
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output().expect("run the binary")
}

/// Run a command that must exit on its own within [`BOUND`], so a regression fails
/// instead of hanging the suite on a daemon that acquired a lock it should have refused.
fn run_bounded(bin: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(bin);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (key, value) in envs {
        command.env(key, value);
    }
    let mut child = command.spawn().expect("spawn the binary");
    let deadline = Instant::now() + BOUND;
    while Instant::now() < deadline {
        if child.try_wait().expect("poll the binary").is_some() {
            return child.wait_with_output().expect("capture output");
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    panic!(
        "{} did not exit on its own within {BOUND:?}; it must fail closed",
        bin.display()
    );
}

/// Bound for a process that must refuse to start or exit on its own.
const BOUND: Duration = Duration::from_secs(10);

/// Assert `failure` exited non-zero and names `pid` as the current holder. The Hub logs
/// the startup error through `tracing` (stdout); the Worker prints it to stderr.
fn assert_held_by(failure: &Output, pid: u32, what: &str) {
    let output = format!(
        "{}{}",
        String::from_utf8_lossy(&failure.stdout),
        String::from_utf8_lossy(&failure.stderr)
    );
    assert!(
        !failure.status.success(),
        "{what} must fail while another process holds the lock\noutput: {output}"
    );
    assert!(
        output.contains(&format!("held by process {pid}")),
        "{what} must name the holder PID {pid}\noutput: {output}"
    );
}

fn wait_exit(child: &mut Child) {
    let _ = child.kill();
    let _ = child.wait();
}

fn worker_yaml(hub_url: &str) -> String {
    format!(
        "hub: '{hub_url}'\nslots: 1\ncapabilities: [shell]\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: ['-c', 'true']\n"
    )
}

#[tokio::test]
async fn a_second_hub_fails_fast_and_a_new_one_starts_after_sigkill() {
    let (hub_bin, _, _) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let home_env = home.to_str().expect("utf-8 home");
    let first_port = free_port();
    let mut first = start_hub_on_port(&hub_bin, &home, first_port).await;
    let holder = first.0.id();

    // A second Hub on the same home must fail closed on the lock, whatever it would bind.
    let second = run_bounded(
        &hub_bin,
        &[],
        &[
            ("MYRLET_HOME", home_env),
            ("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN),
        ],
    );
    assert_held_by(&second, holder, "a second hub");

    // A killed holder leaves the lock file but no kernel lock; a new Hub starts.
    // SAFETY: kill takes a process ID and a signal; it does not dereference pointers.
    let killed = unsafe { libc::kill(holder as i32, libc::SIGKILL) };
    assert_eq!(killed, 0, "SIGKILL the first hub");
    let _ = first.0.wait();
    let third_port = free_port();
    let mut third = start_hub_on_port(&hub_bin, &home, third_port).await;
    wait_exit(&mut third.0);
}

#[tokio::test]
async fn a_second_worker_and_worker_pair_fail_closed_while_a_worker_runs() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let home_env = home.to_str().expect("utf-8 home");
    let port = free_port();
    let url = hub_url(port);
    let mut hub = start_hub_on_port(&hub_bin, &home, port).await;
    let admin = cli(&cli_bin, &home, &url);
    enroll_and_pair(&admin, &worker_bin, &home, &url);
    myrlet_protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        worker_yaml(&url).as_bytes(),
    )
    .expect("write worker.yaml");

    let mut first = spawn_daemon(&worker_bin, &[("MYRLET_HOME", home_env), SHARED_BOUNDARY]);
    let holder = first.0.id();
    // Wait until the Worker is serving its control socket, which it binds only after the
    // lock is held, rather than racing its startup.
    let socket = home.join("worker/control.sock");
    let deadline = Instant::now() + Duration::from_secs(10);
    while !socket.exists() {
        assert!(
            Instant::now() < deadline,
            "the worker never bound its control socket"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
    let lock = home.join("worker/worker.lock");
    assert_eq!(
        std::fs::read_to_string(&lock)
            .expect("the worker lock file")
            .trim(),
        holder.to_string(),
        "the running worker is the recorded holder"
    );

    let second = run_bounded(
        &worker_bin,
        &[],
        &[("MYRLET_HOME", home_env), SHARED_BOUNDARY],
    );
    assert_held_by(&second, holder, "a second worker");

    let paired = run_bounded(
        &worker_bin,
        &["pair", "--hub-url", "http://127.0.0.1:1"],
        &[("MYRLET_HOME", home_env), SHARED_BOUNDARY],
    );
    assert_held_by(&paired, holder, "worker pair");

    // `check-config` never locks: it validates the file while the Worker runs.
    let checked = run(&worker_bin, &["check-config"], &[("MYRLET_HOME", home_env)]);
    assert!(
        checked.status.success(),
        "check-config must not lock: {}",
        String::from_utf8_lossy(&checked.stderr)
    );

    wait_exit(&mut first.0);
    wait_exit(&mut hub.0);
}
