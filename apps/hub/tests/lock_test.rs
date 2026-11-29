//! Single-instance locks across real `hub`, `worker`, and `myrlet` processes.
//!
//! A second process on the same `MYRLET_HOME` must exit non-zero naming the holder PID,
//! `worker pair` must refuse while a Worker runs, and the kernel must release the lock
//! after the holder is `SIGKILL`-ed so a fresh process starts.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::time::{Duration, Instant};

const ADMIN_TOKEN: &str = "e2e-secret";

/// RAII wrapper so a panicking test never leaks a daemon process.
struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn binaries() -> (PathBuf, PathBuf, PathBuf) {
    let hub_bin = PathBuf::from(env!("CARGO_BIN_EXE_hub"));
    let bin_dir = hub_bin.parent().expect("bin dir");
    let worker_bin = bin_dir.join(format!("worker{}", std::env::consts::EXE_SUFFIX));
    let cli_bin = bin_dir.join(format!("myrlet{}", std::env::consts::EXE_SUFFIX));
    for binary in [&worker_bin, &cli_bin] {
        assert!(
            binary.exists(),
            "missing {}: run cargo build --workspace --bins first",
            binary.display()
        );
    }
    (hub_bin, worker_bin, cli_bin)
}

/// Bind an ephemeral localhost port, then release it for the Hub to claim.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

/// Spawn a long-running daemon with detached output, guarded against leaks.
fn spawn_daemon(bin: &Path, envs: &[(&str, &str)]) -> ChildGuard {
    let mut command = Command::new(bin);
    for (key, value) in envs {
        command.env(key, value);
    }
    let child = command
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap_or_else(|error| panic!("spawn {}: {error}", bin.display()));
    ChildGuard(child)
}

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

/// Write the Hub's private `hub/hub.yaml`, which is the only source of its bind address.
fn write_hub_yaml(home: &Path, port: u16) {
    let hub_dir = home.join("hub");
    std::fs::create_dir_all(&hub_dir).expect("create hub dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hub_dir, std::fs::Permissions::from_mode(0o700))
            .expect("private hub dir");
    }
    let path = hub_dir.join("hub.yaml");
    std::fs::write(&path, format!("bindAddr: 127.0.0.1:{port}\n")).expect("write hub.yaml");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("private hub.yaml");
    }
}

/// Poll the Hub health endpoint until it answers (max 10s).
async fn wait_healthy(hub_url: &str) {
    let health = format!("{hub_url}/v1/health");
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if let Ok(response) = client.get(&health).send().await {
            if response.status().is_success() {
                return;
            }
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("hub never healthy at {health}");
}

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

/// Pair one Worker into `home` while a Hub on the same `MYRLET_HOME` is running.
fn enroll_and_pair(
    hub_bin: &Path,
    cli_bin: &Path,
    worker_bin: &Path,
    home: &Path,
    port: u16,
) -> ChildGuard {
    let home_env = home.to_str().expect("utf-8 home");
    write_hub_yaml(home, port);
    let hub = spawn_daemon(
        hub_bin,
        &[
            ("MYRLET_HOME", home_env),
            ("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN),
        ],
    );
    // The Hub must be healthy before it can issue a pairing code.
    let hub_url = format!("http://127.0.0.1:{port}");
    let deadline = Instant::now() + Duration::from_secs(10);
    let code = loop {
        let issued = run(
            cli_bin,
            &["--json", "workers", "enroll"],
            &[
                ("MYRLET_HOME", home_env),
                ("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN),
                ("MYRLET_HUB_URL", &hub_url),
            ],
        );
        if issued.status.success() {
            let body: serde_json::Value =
                serde_json::from_slice(&issued.stdout).expect("enroll json");
            break body["enrollmentCode"].as_str().expect("code").to_owned();
        }
        assert!(Instant::now() < deadline, "hub never issued a pairing code");
        std::thread::sleep(Duration::from_millis(250));
    };
    let paired = run(
        worker_bin,
        &["pair", "--hub-url", &hub_url, "--code", &code],
        &[("MYRLET_HOME", home_env)],
    );
    assert!(
        paired.status.success(),
        "pair failed: {}",
        String::from_utf8_lossy(&paired.stderr)
    );
    myrlet_protocol::paths::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        worker_yaml(&hub_url).as_bytes(),
    )
    .expect("write worker.yaml");
    hub
}

#[tokio::test]
async fn a_second_hub_fails_fast_and_a_new_one_starts_after_sigkill() {
    let (hub_bin, _, _) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let home_env = home.to_str().expect("utf-8 home");
    let first_port = free_port();
    write_hub_yaml(&home, first_port);
    let mut first = spawn_daemon(
        &hub_bin,
        &[
            ("MYRLET_HOME", home_env),
            ("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN),
        ],
    );
    wait_healthy(&format!("http://127.0.0.1:{first_port}")).await;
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
    write_hub_yaml(&home, third_port);
    let mut third = spawn_daemon(
        &hub_bin,
        &[
            ("MYRLET_HOME", home_env),
            ("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN),
        ],
    );
    wait_healthy(&format!("http://127.0.0.1:{third_port}")).await;
    wait_exit(&mut third.0);
}

#[tokio::test]
async fn a_second_worker_and_worker_pair_fail_closed_while_a_worker_runs() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let home_env = home.to_str().expect("utf-8 home");
    let mut hub = enroll_and_pair(&hub_bin, &cli_bin, &worker_bin, &home, free_port());

    let mut first = spawn_daemon(&worker_bin, &[("MYRLET_HOME", home_env)]);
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

    let second = run_bounded(&worker_bin, &[], &[("MYRLET_HOME", home_env)]);
    assert_held_by(&second, holder, "a second worker");

    let paired = run_bounded(
        &worker_bin,
        &["pair", "--hub-url", "http://127.0.0.1:1", "--code", "nope"],
        &[("MYRLET_HOME", home_env)],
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
