//! All-in-one deployment regression: execute the **actual** `docker/myrlet-start.sh`
//! entrypoint against freshly built binaries, covering the full startup lifecycle — first
//! Task completion, identity recovery across a restart and across a paired-but-unapproved
//! persistent state, a separately enrolled Worker staying pending, both daemons'
//! unexpected-exit handling, and the Hub policies staying untouched throughout.
//!
//! Every process these tests start is owned by the `Entrypoint` they spawn, whose `Drop`
//! stops it and the daemons it supervises — on success, on failure, and on a panic alike.
//!
//! The entrypoint uses `wait -n` (Bash 4.3+, as the image provides), so these tests need a
//! modern Bash — `bash` on `PATH`, Homebrew bash, or `MYRLET_TEST_BASH`. They fail loudly on
//! an older shell rather than bending the entrypoint to support one.

use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use myrlet_protocol::ensure_private_dir;

use crate::harness::{
    binaries, cli, enroll_and_pair, field, free_port, shutdown, start_hub_on_port, ChildGuard,
    ADMIN_TOKEN,
};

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

/// Parse the integer immediately following `marker` in `text`.
fn pid_after(text: &str, marker: &str) -> Option<u32> {
    let rest = text.split(marker).nth(1)?;
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// Send a signal to one process. PIDs originate from Child::id and must fit the Unix pid type.
fn signal_process(pid: u32, signal: libc::c_int) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: kill takes a process ID and signal; it does not dereference pointers.
    unsafe { libc::kill(pid, signal) == 0 }
}

/// Send a signal to every process in the isolated entrypoint process group.
fn signal_process_group(pgid: u32, signal: libc::c_int) -> bool {
    let Ok(pgid) = libc::pid_t::try_from(pgid) else {
        return false;
    };
    // SAFETY: a negative PID targets the process group; kill does not dereference pointers.
    unsafe { libc::kill(-pgid, signal) == 0 }
}

/// Whether a pid is still running.
fn pid_alive(pid: u32) -> bool {
    std::process::Command::new("/bin/kill")
        .args(["-0", &pid.to_string()])
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

/// One running `myrlet-start` instance and the Hub it supervises.
struct Entrypoint {
    child: Option<Child>,
    hub_url: String,
    /// The entrypoint's stderr, captured so a failure message can be asserted.
    log_path: PathBuf,
}

impl Entrypoint {
    /// Start the entrypoint against `home`, where the bind address already lives in
    /// `hub/hub.yaml` (the Hub's only source) and the test reads the port from `bind`.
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
        // Configuration is YAML only: the test points the Hub at `hub/hub.yaml` before the
        // entrypoint starts, so no environment variable configures the bind address.
        let child = Command::new(supported_bash())
            .process_group(0)
            .arg(entrypoint())
            .env("MYRLET_HOME", home)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .env("MYRLET_HUB_BIN", hub)
            .env("MYRLET_WORKER_BIN", worker)
            .env("MYRLET_CLI_BIN", cli)
            .stdout(Stdio::null())
            .stderr(log)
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
    /// The entrypoint logs: "myrlet is running (hub pid N, worker pid M)". It prints that
    /// line after approving and applying the local Worker, so a converged Worker does not
    /// prove it is already on disk: this may be read while the line is still buffered.
    fn logged_daemon_pids(&self) -> Option<(u32, u32)> {
        let log = self.log();
        let line = log
            .lines()
            .find(|line| line.contains("myrlet is running (hub pid"))?;
        Some((
            pid_after(line, "hub pid ")?,
            pid_after(line, "worker pid ")?,
        ))
    }

    /// Wait for both daemon pids the entrypoint logs once it is supervising them.
    ///
    /// Approval converges before that log line is written, so reading the log once races
    /// it. Poll instead of sleeping a fixed time, and fail with the captured log.
    fn daemon_pids(&self, limit: Duration) -> (u32, u32) {
        let deadline = Instant::now() + limit;
        loop {
            if let Some(pids) = self.logged_daemon_pids() {
                return pids;
            }
            if Instant::now() >= deadline {
                panic!(
                    "the entrypoint never logged both daemon pids within {limit:?}\n--- entrypoint log ---\n{}",
                    self.log()
                );
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Wait for the entrypoint to exit (with a bound) and return its status.
    ///
    /// A timeout uses the same process-group fallback as Drop, but skips the grace period:
    /// this path has already exceeded its expected lifetime and must not leave daemons behind.
    fn wait_exit(&mut self, limit: Duration) -> ExitStatus {
        let deadline = Instant::now() + limit;
        loop {
            let result = self
                .child
                .as_mut()
                .expect("entrypoint still running")
                .try_wait();
            match result {
                Ok(Some(status)) => return status,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(100));
                }
                Ok(None) => break,
                Err(error) => {
                    let _ = self.terminate_with_grace(Duration::ZERO);
                    panic!("failed to wait for myrlet-start: {error}");
                }
            }
        }
        let _ = self.terminate_with_grace(Duration::ZERO);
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
        panic!(
            "timed out waiting for {what}\n--- entrypoint log ---\n{}",
            self.log()
        );
    }

    /// Stop the entrypoint and whatever it still supervises; used on every exit path.
    ///
    /// SIGTERM is the path docker stop takes: the entrypoint's existing trap stops and
    /// reaps both daemons. If that graceful path times out, SIGKILL targets the isolated
    /// process group, covering the Hub, Worker, and their ordinary descendants.
    fn terminate(&mut self) -> Option<ExitStatus> {
        self.terminate_with_grace(Duration::from_secs(10))
    }

    /// Send SIGTERM to the entrypoint, then force-kill its process group after the grace
    /// period. This function is deliberately best-effort so Drop can call it while unwinding.
    fn terminate_with_grace(&mut self, grace_period: Duration) -> Option<ExitStatus> {
        let mut child = self.child.take()?;
        let pid = child.id();

        // A failed entrypoint may have exited without reaping its descendants. Its process
        // group remains the cleanup boundary; a successful graceful exit already reaped them.
        if let Ok(Some(status)) = child.try_wait() {
            if !status.success() {
                let _ = signal_process_group(pid, libc::SIGKILL);
            }
            return Some(status);
        }

        let _ = signal_process(pid, libc::SIGTERM);
        let deadline = Instant::now() + grace_period;
        loop {
            match child.try_wait() {
                Ok(Some(status)) => {
                    if !status.success() {
                        let _ = signal_process_group(pid, libc::SIGKILL);
                    }
                    return Some(status);
                }
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(50));
                }
                Ok(None) | Err(_) => break,
            }
        }

        // The leader did not complete its graceful shutdown. Kill every process that
        // inherited the dedicated group, then reap the direct child as well.
        let _ = signal_process_group(pid, libc::SIGKILL);
        let _ = child.kill();
        child.wait().ok()
    }

    /// Stop the entrypoint with SIGTERM; it forwards to both daemons and exits cleanly.
    fn stop(&mut self) {
        let status = self.terminate().expect("entrypoint still running");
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
        // Drop must never panic: it can run during an existing panic unwind. Allow a short
        // graceful window, then terminate the whole isolated group on a best-effort basis.
        let _ = self.terminate_with_grace(Duration::from_secs(1));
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
        // The test chooses the port by writing `hub/hub.yaml` before the entrypoint starts;
        // that file is the Hub's only bind-address source, so the entrypoint never has to
        // invent one (and never reads a bind environment variable).
        crate::harness::write_hub_yaml(home, bind.rsplit(':').next().unwrap().parse().unwrap());
        Entrypoint::start(hub, worker, cli, home, bind, &self.path(log_name))
    }
}

/// Poll until the single local Worker is online, approved, and reporting its inventory;
/// return its id.
fn wait_worker_approved(entry: &Entrypoint, cli: &Path, home: &Path, what: &str) -> String {
    let (_, id) = entry.poll(cli, home, what, Duration::from_secs(60), |run| {
        let list = run(&["--json", "workers", "list"])?;
        let worker = list["workers"].as_array()?.first()?.clone();
        let online = worker["online"].as_bool()?;
        let approved = worker["approval"] == "approved";
        let reported = !worker["inventory"].is_null();
        let id = worker["workerId"].as_str()?.to_owned();
        (online && approved && reported).then_some((worker, id))
    });
    id
}

/// Submit one Task for the all-in-one Worker's default `process` Executor.
///
/// Returns `None` while the Hub is still starting, so a poll can retry; a real rejection
/// (e.g. an unregistered capability) panics instead of being retried as a timeout.
fn submit_shell_task(entry: &Entrypoint, cli: &Path, home: &Path, key: &str) -> Option<String> {
    let created = entry.cli(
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
            "--preferred-executor-kind",
            "process",
        ],
    )?;
    created["id"].as_str().map(str::to_owned)
}

#[tokio::test]
async fn a_fresh_install_reaches_a_completed_first_task() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let bind = format!("127.0.0.1:{}", free_port());

    let mut entry = fixture.start(&hub_bin, &worker_bin, &cli_bin, &home, &bind, "fresh.log");
    let local_id = wait_worker_approved(&entry, &cli_bin, &home, "the local worker approved");

    // A Task requiring a registered capability can run on the default `process` Executor.
    let registered = entry
        .cli(
            &cli_bin,
            &home,
            &[
                "--json",
                "capabilities",
                "add",
                "shell",
                "--description",
                "local shell",
            ],
        )
        .expect("the Hub issued the Admin capability list");
    assert_eq!(registered["capability"]["name"], "shell", "{registered}");
    let task = entry
        .poll(
            &cli_bin,
            &home,
            "the first task's submission",
            Duration::from_secs(10),
            |_| submit_shell_task(&entry, &cli_bin, &home, "first-task"),
        )
        .to_owned();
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
        field(&shown, "claimedWorkerId").and_then(|id| id.as_str()),
        Some(local_id.as_str()),
        "claimed by the local worker: {shown}"
    );

    entry.stop();
}

/// Recover the local Worker from a genuine "paired, but never approved or applied" state.
///
/// The fixture uses the product's own Hub, CLI, and Worker pairing, then stops the Hub;
/// the entrypoint must recover that exact identity from the persistent data directory.
/// Every precondition is asserted before the entrypoint runs, which replaces the old race
/// where a kill could land after the Worker had already converged.
#[tokio::test]
async fn the_entrypoint_converges_a_paired_worker_left_unapproved() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let fixture = Fixture::new();
    let home = fixture.home();
    let port = free_port();
    let bind = format!("127.0.0.1:{port}");

    // Pair a local Worker into the directory the entrypoint will use, then stop the Hub so
    // the entrypoint binds the same port and opens the same database.
    let worker_id = {
        let mut hub = start_hub_on_port(&hub_bin, &home, port).await;
        let hub_url = format!("http://127.0.0.1:{port}");
        let admin = cli(&cli_bin, &home, &hub_url);
        enroll_and_pair(&admin, &worker_bin, &home, &hub_url);

        let credentials = home.join("worker/credentials.json");
        let document = std::fs::read_to_string(&credentials).expect("pairing wrote credentials");
        let parsed: serde_json::Value = serde_json::from_str(&document).expect("credentials");
        let worker_id = parsed["workerId"]
            .as_str()
            .expect("the credential names a worker")
            .to_owned();

        // The interrupted-state preconditions, stated explicitly while the Hub is up.
        let list = admin.run(&["--json", "workers", "list"]);
        assert_eq!(
            list["workers"].as_array().map(Vec::len),
            Some(1),
            "exactly one Worker is enrolled before the entrypoint runs"
        );
        let detail = admin.run(&["--json", "workers", "show", &worker_id]);
        assert_eq!(detail["worker"]["approval"], "pending", "{detail}");
        assert!(
            detail["worker"]["inventory"].is_null(),
            "the Worker never connected, so nothing was reported: {detail}"
        );
        let policies = admin.run(&["--json", "policy", "show"]);
        assert_eq!(policies["requireWorkerApproval"], true);
        assert!(
            !home.join("worker/worker.yaml").exists(),
            "the entrypoint still owns writing the default worker configuration"
        );

        shutdown(&mut hub.0, "the fixture hub");
        worker_id
    };

    let mut entry = fixture.start(
        &hub_bin,
        &worker_bin,
        &cli_bin,
        &home,
        &bind,
        "recovered.log",
    );
    let recovered_id =
        wait_worker_approved(&entry, &cli_bin, &home, "recovery of the paired worker");
    assert_eq!(
        recovered_id, worker_id,
        "the entrypoint recovers the credential-bound identity"
    );
    let list = entry
        .cli(&cli_bin, &home, &["--json", "workers", "list"])
        .expect("workers list");
    assert_eq!(
        list["workers"].as_array().map(Vec::len),
        Some(1),
        "the entrypoint enrolls no additional Worker"
    );
    let detail = entry
        .cli(&cli_bin, &home, &["--json", "workers", "show", &worker_id])
        .expect("workers show");
    assert_eq!(detail["worker"]["approval"], "approved", "{detail}");
    assert!(
        !detail["worker"]["inventory"].is_null(),
        "the recovered Worker reports its inventory: {detail}"
    );
    let policies = entry
        .cli(&cli_bin, &home, &["--json", "policy", "show"])
        .expect("policy show");
    assert_eq!(policies["requireWorkerApproval"], true);

    entry.stop();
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
        "hub: '{}'\nslots: 1\ncapabilities: [shell]\nexecutors:\n  - {{kind: process, path: /bin/sh, args: ['-c', 'true']}}\n",
        entry.hub_url
    );
    myrlet_protocol::paths::write_private_file_atomic(
        &other_home.join("worker/worker.yaml"),
        worker_yaml.as_bytes(),
    )
    .expect("write other yaml");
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
        !other_detail["worker"]["inventory"].is_null(),
        "the other worker reported inventory: {other_detail}"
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
    let (hub_pid, worker_pid) = entry.daemon_pids(Duration::from_secs(10));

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
    let (hub_pid, worker_pid) = entry.daemon_pids(Duration::from_secs(10));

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
    assert!(
        !detail["worker"]["inventory"].is_null(),
        "the local worker reports its inventory: {detail}"
    );
    let policies = entry
        .cli(&cli_bin, &home, &["--json", "policy", "show"])
        .expect("policy show");
    assert_eq!(policies["requireWorkerApproval"], true);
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

    restarted.stop();
}

/// Spawn a SIGTERM-resistant process-group leader and a second member of its group.
///
/// The second process is owned by the test, so it can be reaped directly after group cleanup.
fn spawn_stubborn_process_group() -> (Entrypoint, ChildGuard) {
    let leader = Command::new("/bin/sh")
        .arg("-c")
        .arg("trap '' TERM; exec sleep 60")
        .process_group(0)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn stubborn process-group leader");
    let pgid = i32::try_from(leader.id()).expect("process id fits process-group type");
    let entry = Entrypoint {
        child: Some(leader),
        hub_url: String::new(),
        log_path: PathBuf::new(),
    };

    let member = Command::new("/bin/sh")
        .arg("-c")
        .arg("trap '' TERM; exec sleep 60")
        .process_group(pgid)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn stubborn process-group member");
    (entry, ChildGuard(member))
}

/// The member ignores SIGTERM, so it must exit only after the group receives SIGKILL.
fn assert_group_member_killed(member: &mut ChildGuard) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match member.0.try_wait().expect("wait for process-group member") {
            Some(status) => {
                assert!(
                    !status.success(),
                    "the SIGTERM-resistant process-group member must be force-killed"
                );
                return;
            }
            None if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            None => panic!("the process-group member survived cleanup"),
        }
    }
}

#[test]
fn dropping_during_unwind_kills_the_process_group_without_double_panic() {
    let (entry, mut member) = spawn_stubborn_process_group();

    // Drop runs while another panic is unwinding; a cleanup panic would abort the test process.
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _entry = entry;
        panic!("exercise EntryPoint::drop during unwinding");
    }));
    assert!(unwound.is_err(), "the intentional panic should be caught");

    assert_group_member_killed(&mut member);
}

#[test]
fn wait_exit_timeout_kills_the_entire_process_group() {
    let (mut entry, mut member) = spawn_stubborn_process_group();

    let timed_out = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        entry.wait_exit(Duration::from_millis(100));
    }));
    assert!(timed_out.is_err(), "the stubborn entrypoint must time out");

    assert_group_member_killed(&mut member);
}
