//! All-in-one deployment regression: execute the **actual** `docker/myrlet-start.sh`
//! entrypoint against freshly built binaries, covering the full startup lifecycle — first
//! Task completion, identity recovery across a restart and across an interrupted first boot,
//! a separately enrolled Worker staying pending, both daemons' unexpected-exit handling, and
//! the Hub policies staying untouched throughout.
//!
//! The entrypoint uses `wait -n` (Bash 4.3+, as the image provides), so these tests need a
//! modern Bash — `bash` on `PATH`, Homebrew bash, or `MYRLET_TEST_BASH`. They fail loudly on
//! an older shell rather than bending the entrypoint to support one.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use myrlet_protocol::ensure_private_dir;

use crate::harness::{binaries, field, ADMIN_TOKEN};

/// The entrypoint shipped in the image, located relative to this crate.
fn entrypoint() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../docker/myrlet-start.sh")
        .canonicalize()
        .expect("docker/myrlet-start.sh exists")
}

/// A Bash that supports `wait -n` (4.3+), which the production image provides.
///
/// Tries `MYRLET_TEST_BASH`, then `bash` on `PATH`, then the common Homebrew paths. The test
/// fails loudly if none is 4.3+ rather than silently mis-supervising: it is meant to run
/// under a supported Bash, not to make the entrypoint support an old one (macOS ships 3.2).
fn supported_bash() -> PathBuf {
    let candidates: Vec<PathBuf> = std::env::var_os("MYRLET_TEST_BASH")
        .map(PathBuf::from)
        .into_iter()
        .chain(["bash", "/opt/homebrew/bin/bash", "/usr/local/bin/bash"].map(PathBuf::from))
        .collect();
    let mut seen = Vec::new();
    for bash in candidates {
        let Ok(output) = Command::new(&bash)
            .arg("-c")
            .arg("echo ${BASH_VERSINFO[0]}.${BASH_VERSINFO[1]}")
            .output()
        else {
            continue;
        };
        let version = String::from_utf8_lossy(&output.stdout);
        let mut parts = version.trim().split('.');
        let major: u32 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        let minor: u32 = parts.next().and_then(|v| v.parse().ok()).unwrap_or(0);
        if (major, minor) >= (4, 3) {
            return bash;
        }
        seen.push(format!("{} ({major}.{minor})", bash.display()));
    }
    panic!(
        "the entrypoint needs Bash 4.3+ (wait -n); found only {}. \
         Set MYRLET_TEST_BASH to a modern bash.",
        seen.join(", ")
    );
}

fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind port");
    listener.local_addr().expect("addr").port()
}

/// Parse the integer immediately following `marker` in `text`.
fn pid_after(text: &str, marker: &str) -> Option<u32> {
    let rest = text.split(marker).nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Whether a pid is still running.
fn pid_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// Whether anything is listening on `port` yet.
fn port_in_use(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_err()
}

/// SIGKILL an entrypoint and every daemon it spawned, modelling an abrupt stop that runs no
/// cleanup. Daemons are killed by the pids the entrypoint logged when known; any process
/// still listening on `port` is reaped too, since a SIGKILL'd entrypoint cannot clean up.
fn kill_tree(entry: &mut Entrypoint, port: u16) {
    let entry_pid = entry.child.as_ref().map(std::process::Child::id);
    let daemons = port_listener_pids(port);
    if let Some(pid) = entry_pid {
        let _ = Command::new("/bin/kill")
            .args(["-KILL", &pid.to_string()])
            .status();
    }
    if let Some(mut child) = entry.child.take() {
        let _ = child.wait();
    }
    for pid in daemons {
        let _ = Command::new("/bin/kill")
            .args(["-KILL", &pid.to_string()])
            .status();
    }
    // A Worker binds no port; reap it by the pid the entrypoint reported if it got that far.
    if let Some((_, worker_pid)) = entry.daemon_pids() {
        let _ = Command::new("/bin/kill")
            .args(["-KILL", &worker_pid.to_string()])
            .status();
    }
}

/// PIDs listening on `port`, via `lsof` (present on macOS and the CI runner). Empty if none.
fn port_listener_pids(port: u16) -> Vec<u32> {
    let output = Command::new("lsof")
        .args(["-t", "-nP", &format!("-iTCP:{port}"), "-sTCP:LISTEN"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match output {
        Ok(output) => String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter_map(|line| line.trim().parse().ok())
            .collect(),
        Err(_) => Vec::new(),
    }
}

/// One running `myrlet-start` instance and the Hub it supervises.
struct Entrypoint {
    child: Option<Child>,
    hub_url: String,
    /// The entrypoint's stderr, captured so a failure message can be asserted.
    log_path: PathBuf,
}

impl Entrypoint {
    fn start(
        hub: &Path,
        worker: &Path,
        cli: &Path,
        home: &Path,
        bind: &str,
        log_path: &Path,
    ) -> Self {
        let port = bind.rsplit(':').next().expect("port");
        let hub_url = format!("http://127.0.0.1:{port}");
        let log = std::fs::File::create(log_path).expect("create entrypoint log");
        let child = Command::new(supported_bash())
            .arg(entrypoint())
            .env("MYRLET_HOME", home)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .env("MYRLET_HUB_BIND", bind)
            .env("MYRLET_HUB_BIN", hub)
            .env("MYRLET_WORKER_BIN", worker)
            .env("MYRLET_CLI_BIN", cli)
            .stdout(Stdio::null())
            .stderr(Stdio::from(log))
            .spawn()
            .expect("spawn myrlet-start");
        Self {
            child: Some(child),
            hub_url,
            log_path: log_path.to_path_buf(),
        }
    }

    /// The entrypoint's captured stderr so far.
    fn log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    /// The `(hub, worker)` pids the entrypoint reported it started, if it got that far.
    ///
    /// The entrypoint logs: "myrlet is running (hub pid N, worker pid M)".
    fn daemon_pids(&self) -> Option<(u32, u32)> {
        let log = self.log();
        let line = log
            .lines()
            .find(|line| line.contains("myrlet is running (hub pid"))?;
        Some((
            pid_after(line, "hub pid ")?,
            pid_after(line, "worker pid ")?,
        ))
    }

    /// Wait for the entrypoint to exit (with a bound) and return its status.
    fn wait_exit(&mut self, limit: Duration) -> ExitStatus {
        let mut child = self.child.take().expect("entrypoint still running");
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if let Some(status) = child.try_wait().expect("try_wait") {
                return status;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let _ = child.kill();
        let _ = child.wait();
        panic!("myrlet-start did not exit within {limit:?}");
    }

    /// One `myrlet` CLI call against this instance's Hub, parsed as JSON.
    ///
    /// Returns `None` while the Hub is still starting (a transport failure), so a poll can
    /// retry; a non-transport failure panics with the CLI's message.
    fn cli(&self, cli: &Path, home: &Path, args: &[&str]) -> Option<serde_json::Value> {
        let output = Command::new(cli)
            .args(args)
            .env("MYRLET_HOME", home)
            .env("MYRLET_HUB_URL", &self.hub_url)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .stdin(Stdio::null())
            .output()
            .expect("run myrlet cli");
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            if stderr.contains("transport failure") || stderr.contains("connect") {
                return None; // the Hub is not listening yet
            }
            panic!("myrlet {args:?} failed: {stderr}");
        }
        serde_json::from_slice(&output.stdout).ok()
    }

    /// Poll until `probe` returns a value, feeding it a CLI runner that returns `None`
    /// while the Hub is still starting.
    fn poll<T>(
        &self,
        cli: &Path,
        home: &Path,
        what: &str,
        limit: Duration,
        mut probe: impl FnMut(&dyn Fn(&[&str]) -> Option<serde_json::Value>) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            let run = |args: &[&str]| self.cli(cli, home, args);
            if let Some(value) = probe(&run) {
                return value;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        panic!("timed out waiting for {what}");
    }

    /// Stop the entrypoint with SIGTERM; it forwards to both daemons and exits cleanly.
    fn stop(&mut self) {
        let Some(child) = self.child.as_ref() else {
            return;
        };
        let pid = child.id();
        let _ = Command::new("/bin/kill")
            .args(["-TERM", &pid.to_string()])
            .status();
        let status = self.wait_exit(Duration::from_secs(10));
        assert!(
            status.success(),
            "a SIGTERM shutdown exits cleanly: {status}"
        );
    }
}

/// Enroll and pair one extra Worker against the entrypoint's Hub, returning its id.
///
/// Uses the Admin CLI to issue a code and the Worker binary to pair into its own home, so
/// it never shares the entrypoint's identity.
fn enroll_extra_worker(entry: &Entrypoint, cli: &Path, worker: &Path, other_home: &Path) -> String {
    let issued = {
        let output = Command::new(cli)
            .args(["--json", "workers", "enroll"])
            .env("MYRLET_HOME", other_home)
            .env("MYRLET_HUB_URL", &entry.hub_url)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .stdin(Stdio::null())
            .output()
            .expect("run myrlet workers enroll");
        assert!(
            output.status.success(),
            "workers enroll failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).expect("enroll json")
    };
    let code = issued["enrollmentCode"].as_str().expect("enrollment code");
    let output = Command::new(worker)
        .args(["pair", "--hub-url", &entry.hub_url, "--code", code])
        .env("MYRLET_HOME", other_home)
        .output()
        .expect("run worker pair");
    assert!(
        output.status.success(),
        "worker pair failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let creds = std::fs::read_to_string(other_home.join("worker/credentials.json"))
        .expect("other worker credentials");
    let parsed: serde_json::Value = serde_json::from_str(&creds).expect("credentials json");
    parsed["workerId"].as_str().expect("workerId").to_owned()
}

impl Drop for Entrypoint {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// A temporary directory plus per-instance log paths inside it.
struct Fixture {
    directory: tempfile::TempDir,
}

impl Fixture {
    fn new() -> Self {
        Self {
            directory: tempfile::tempdir().expect("temp dir"),
        }
    }

    fn home(&self) -> PathBuf {
        let home = self.directory.path().join("home");
        ensure_private_dir(&home).expect("create home");
        home
    }

    fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    fn start(
        &self,
        hub: &Path,
        worker: &Path,
        cli: &Path,
        home: &Path,
        bind: &str,
        log_name: &str,
    ) -> Entrypoint {
        Entrypoint::start(hub, worker, cli, home, bind, &self.path(log_name))
    }
}

/// Poll until the single local Worker is online, approved, and applied; return its id.
fn wait_worker_approved(entry: &Entrypoint, cli: &Path, home: &Path, what: &str) -> String {
    let (_, id) = entry.poll(cli, home, what, Duration::from_secs(60), |run| {
        let list = run(&["--json", "workers", "list"])?;
        let worker = list["workers"].as_array()?.first()?.clone();
        let online = worker["online"].as_bool()?;
        let approved = worker["approval"] == "approved";
        let applied = worker["configurationPending"] == false;
        let id = worker["workerId"].as_str()?.to_owned();
        (online && approved && applied).then_some((worker, id))
    });
    id
}

/// Submit one Task for the all-in-one Worker's `shell`/`exec-shell` Slot.
fn submit_shell_task(entry: &Entrypoint, cli: &Path, home: &Path, key: &str) -> String {
    let created = entry
        .cli(
            cli,
            home,
            &[
                "--json",
                "tasks",
                "submit",
                "--idempotency-key",
                key,
                "--title",
                "all-in-one first task",
                "--prompt",
                "run the local shell",
                "--capability",
                "shell",
                "--preferred-executor-id",
                "exec-shell",
            ],
        )
        .expect("submit task");
    created["id"].as_str().expect("task id").to_owned()
}

#[tokio::test]
async fn a_fresh_install_reaches_a_completed_first_task() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "fresh.log");
    let local_id = wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");

    // A Task the default `shell`/`exec-shell` Slot can run is claimed and reaches `finished`.
    let task = submit_shell_task(&entry, &cli_bin, &home, "first-task");
    entry.poll(
        &cli_bin,
        &home,
        "the first task to finish",
        Duration::from_secs(30),
        |run| {
            let shown = run(&["--json", "tasks", "show", &task])?;
            (field(&shown, "status")?.as_str()? == "finished").then_some(())
        },
    );
    let shown = entry
        .cli(&cli_bin, &home, &["--json", "tasks", "show", &task])
        .expect("task show");
    assert_eq!(
        field(&shown, "currentDelivery").and_then(|delivery| delivery["workerId"].as_str()),
        Some(local_id.as_str()),
        "delivered by the local worker: {shown}"
    );

    entry.stop();
}

#[tokio::test]
async fn a_restart_completes_convergence_interrupted_after_pairing() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    // First boot pairs (credentials.json is written before the Worker starts), then is
    // killed mid-startup so approval/apply never completes. The whole tree is killed — the
    // entrypoint, and the Hub/Worker it spawned — because a SIGKILL'd entrypoint cannot run
    // its own cleanup (this models an abrupt container stop).
    let mut first = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "interrupted.log",
    );
    let credentials = home.join("worker/credentials.json");
    let deadline = Instant::now() + Duration::from_secs(30);
    while !credentials.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        credentials.exists(),
        "the interrupted boot paired before exit"
    );
    let port: u16 = bind
        .rsplit(':')
        .next()
        .expect("port")
        .parse()
        .expect("port");
    kill_tree(&mut first, port);
    // Wait until the port is free so the restart can bind it.
    let deadline = Instant::now() + Duration::from_secs(10);
    while port_in_use(port) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!port_in_use(port), "the interrupted tree released the port");

    // Restart on the same data directory recovers the paired identity and converges.
    let mut restarted = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "resumed.log");
    let local_id = wait_worker_approved(&restarted, &cli_bin, &home, "convergence after restart");
    let detail = restarted
        .cli(&cli_bin, &home, &["--json", "workers", "show", &local_id])
        .expect("workers show");
    assert_eq!(
        detail["appliedRevision"], detail["reportedRevision"],
        "the restarted entrypoint applied the report: {detail}"
    );
    let policies = restarted
        .cli(&cli_bin, &home, &["--json", "policy", "show"])
        .expect("policy show");
    assert_eq!(policies["requireWorkerApproval"], true);
    assert_eq!(policies["requireConfigurationApply"], true);

    restarted.stop();
}

#[tokio::test]
async fn a_separately_enrolled_worker_connects_but_stays_pending() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "other.log");
    let local_id = wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");

    // Pair a second Worker into its own home and actually run its daemon.
    let other_home = fixture.path("other-home");
    ensure_private_dir(&other_home).expect("create other home");
    let other_id = enroll_extra_worker(&entry, &cli_bin, &worker_bin, &other_home);
    assert_ne!(other_id, local_id);
    let worker_yaml = format!(
        "hubUrl: '{}'\nslots:\n  - slotId: other-slot\n    capabilities: [{{name: shell, state: available}}]\n    executors:\n      - {{id: exec-other, kind: process, program: /bin/sh, args: ['-c', 'true']}}\n",
        entry.hub_url
    );
    std::fs::write(other_home.join("worker/worker.yaml"), worker_yaml).expect("write other yaml");
    let other_daemon = Command::new(&worker_bin)
        .env("MYRLET_HOME", &other_home)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the other worker daemon");
    struct Reap(std::process::Child);
    impl Drop for Reap {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
    let _reap = Reap(other_daemon);

    // The other Worker connects and reports inventory, yet stays pending and unapplied.
    let (other, _) = entry.poll(
        &cli_bin,
        &home,
        "the other worker online and reporting",
        Duration::from_secs(30),
        |run| {
            let list = run(&["--json", "workers", "list"])?;
            let worker = list["workers"]
                .as_array()?
                .iter()
                .find(|w| w["workerId"].as_str() == Some(other_id.as_str()))?
                .clone();
            worker["online"].as_bool()?.then_some((worker, ()))
        },
    );
    assert_eq!(other["approval"], "pending", "other: {other}");
    let other_detail = entry
        .cli(&cli_bin, &home, &["--json", "workers", "show", &other_id])
        .expect("other show");
    assert!(
        other_detail["reportedRevision"].is_u64(),
        "the other worker reported inventory: {other_detail}"
    );
    assert!(
        other_detail["appliedRevision"].is_null(),
        "the other worker is not applied: {other_detail}"
    );

    entry.stop();
}

#[tokio::test]
async fn an_unexpected_worker_exit_stops_the_hub_and_fails() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "worker-dies.log",
    );
    wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");
    let (hub_pid, worker_pid) = entry.daemon_pids().expect("daemon pids logged");

    let _ = Command::new("/bin/kill")
        .args(["-KILL", &worker_pid.to_string()])
        .status();

    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "an unexpected daemon exit fails: {status}"
    );
    let deadline = Instant::now() + Duration::from_secs(5);
    while pid_alive(hub_pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!pid_alive(hub_pid), "the Hub was stopped and reaped");
    assert!(entry.log().contains("a Myrlet daemon exited unexpectedly"));
}

#[tokio::test]
async fn an_unexpected_hub_exit_stops_the_worker_and_fails() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "hub-dies.log",
    );
    wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");
    let (hub_pid, worker_pid) = entry.daemon_pids().expect("daemon pids logged");

    let _ = Command::new("/bin/kill")
        .args(["-KILL", &hub_pid.to_string()])
        .status();

    let status = entry.wait_exit(Duration::from_secs(15));
    assert!(
        !status.success(),
        "an unexpected daemon exit fails: {status}"
    );
    let deadline = Instant::now() + Duration::from_secs(10);
    while pid_alive(worker_pid) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(!pid_alive(worker_pid), "the Worker was stopped and reaped");
}

#[tokio::test]
async fn the_entrypoint_converges_its_local_worker_on_fresh_boot_and_restart() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    // --- Fresh install -------------------------------------------------------
    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "main.log");
    let local_id = wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");
    let detail = entry
        .cli(&cli_bin, &home, &["--json", "workers", "show", &local_id])
        .expect("workers show");
    assert_eq!(
        detail["appliedRevision"], detail["reportedRevision"],
        "the local worker's configuration is applied: {detail}"
    );
    let policies = entry
        .cli(&cli_bin, &home, &["--json", "policy", "show"])
        .expect("policy show");
    assert_eq!(policies["requireWorkerApproval"], true);
    assert_eq!(policies["requireConfigurationApply"], true);
    let creds = std::fs::read_to_string(home.join("worker/credentials.json"))
        .expect("credentials written by the entrypoint");
    assert!(
        creds.contains(&local_id),
        "credentials name the local worker"
    );

    entry.stop();

    // --- Restart on the same persistent data directory -----------------------
    // The identity is recovered from the credential file, not re-paired: the restart
    // converges the very Worker whose credentials already exist, and enrolls no second one.
    let mut restarted = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "resumed.log");
    let restarted_id = wait_worker_approved(&restarted, &cli_bin, &home, "restart convergence");
    assert_eq!(restarted_id, local_id, "restart reuses the paired identity");
    let list = restarted
        .cli(&cli_bin, &home, &["--json", "workers", "list"])
        .expect("workers list");
    assert_eq!(
        list["workers"].as_array().map(Vec::len),
        Some(1),
        "the restart does not enrol another Worker"
    );
    let policies = restarted
        .cli(&cli_bin, &home, &["--json", "policy", "show"])
        .expect("policy show");
    assert_eq!(policies["requireWorkerApproval"], true);
    assert_eq!(policies["requireConfigurationApply"], true);

    restarted.stop();
}
