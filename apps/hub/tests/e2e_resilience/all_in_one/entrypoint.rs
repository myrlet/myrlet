//! The all-in-one entrypoint fixture: starts the real `docker/myrlet-start.sh`, owns
//! every process it supervises, and exposes bounded CLI polling to the scenario modules.
//!
//! The entrypoint uses `wait -n` (Bash 4.3+, as the image provides), so these tests need a
//! modern Bash — `bash` on `PATH`, Homebrew bash, or `MYRLET_TEST_BASH`.

use std::io::Write;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use protocol::ensure_private_dir;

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
pub(crate) fn signal_process(pid: u32, signal: libc::c_int) -> bool {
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
pub(crate) fn pid_alive(pid: u32) -> bool {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return false;
    };
    // SAFETY: kill(pid, 0) only probes for the process; it accesses no memory.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// One running `myrlet-start` instance and the Hub it supervises.
pub(crate) struct Entrypoint {
    pub(crate) child: Option<Child>,
    pub(crate) hub_url: String,
    /// The data root this instance was started with.
    pub(crate) home: PathBuf,
    /// The entrypoint's stderr, captured so a failure message can be asserted.
    pub(crate) log_path: PathBuf,
}

impl Entrypoint {
    /// Start the entrypoint against `home`, where the bind address already lives in
    /// `hub/hub.yaml` (the Hub's only source) and the test reads the port from `bind`.
    pub(crate) fn start(
        binaries: (&Path, &Path, &Path),
        home: &Path,
        bind: &str,
        log_path: &Path,
        boundary: Option<&str>,
        envs: &[(&str, &str)],
    ) -> Self {
        let (hub, worker, cli) = binaries;
        let port = bind.rsplit(':').next().expect("port");
        let hub_url = format!("http://127.0.0.1:{port}");
        // A fresh local Hub has no Admin credential. The production entrypoint creates one
        // over Local Root, which accepts only UID 0; an unprivileged test process cannot
        // claim that, so the fixture supplies the same kind of revocable per-device
        // credential the operator bootstrap produces.
        // Pre-seed the same root-only Admin home the entrypoint reads, because an
        // unprivileged test process cannot be the UID-0 peer Local Root requires. The seed
        // creates the schema and the credential in one SQLite file, so it must precede the
        // Hub's first start. The entrypoint itself writes hub.yaml; create it here so the
        // seed's store opens the same file the Hub will.
        // Seed the Hub database with the SAME writer the Hub uses, so the schema and the
        // credential row are created together before first start.
        let admin_home = home.join("operator-home");
        protocol::ensure_private_dir(&admin_home).expect("admin home");
        // A deliberately hostile layout (a symlinked managed directory) is refused before any
        // credential is needed; seeding it would only trip the same path safety the entrypoint
        // is being tested for.
        if !home.join("hub").is_symlink() {
            crate::harness::prepare_seeded_home(home, &hub_url);
        }
        // Copy the entrypoint's own credential into its root-only home.
        if let Ok(bytes) = std::fs::read(home.join("credentials.json")) {
            std::fs::write(admin_home.join("credentials.json"), bytes)
                .expect("copy admin credential into the root-only home");
        }
        #[cfg(unix)]
        if admin_home.join("credentials.json").exists() {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(
                admin_home.join("credentials.json"),
                std::fs::Permissions::from_mode(0o600),
            )
            .expect("admin credential mode");
        }
        let log = std::fs::File::create(log_path).expect("create entrypoint log");
        // Configuration is YAML only: the test points the Hub at `hub/hub.yaml` before the
        // entrypoint starts, so no environment variable configures the bind address.
        let mut command = Command::new(supported_bash());
        command.process_group(0).arg(entrypoint());
        match boundary {
            Some(value) => {
                command.env("MYRLET_WORKER_EXECUTION_BOUNDARY", value);
            }
            None => {
                command.env_remove("MYRLET_WORKER_EXECUTION_BOUNDARY");
            }
        }
        // The root-only Admin home is under the test's disposable tree, never /var.
        command
            .env("MYRLET_HOME", home)
            .env("MYRLET_ADMIN_HOME", &admin_home)
            .env_remove("MYRLET_ADMIN_TOKEN")
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .env_remove("MYRLET_HUB_URL")
            .env_remove("MYRLET_HUB_CA_FILE")
            .env("MYRLET_HUB_BIN", hub)
            .env("MYRLET_WORKER_BIN", worker)
            .env("MYRLET_CLI_BIN", cli)
            .stdout(Stdio::null())
            .stderr(log);
        for (key, value) in envs {
            command.env(key, value);
        }
        let child = command.spawn().expect("spawn myrlet-start");
        Self {
            child: Some(child),
            hub_url,
            home: home.to_path_buf(),
            log_path: log_path.to_path_buf(),
        }
    }

    /// The entrypoint's captured stderr so far.
    pub(crate) fn log(&self) -> String {
        std::fs::read_to_string(&self.log_path).unwrap_or_default()
    }

    /// The `(hub, worker)` pids the entrypoint reported it started, if it got that far.
    ///
    /// The entrypoint logs: "myrlet is running (hub pid N, worker pid M)". It prints that
    /// line after approving and applying the local Worker, so a converged Worker does not
    /// prove it is already on disk: this may be read while the line is still buffered.
    pub(crate) fn logged_daemon_pids(&self) -> Option<(u32, u32)> {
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
    pub(crate) fn daemon_pids(&self, limit: Duration) -> (u32, u32) {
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
    pub(crate) fn wait_exit(&mut self, limit: Duration) -> ExitStatus {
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
    pub(crate) fn cli(&self, cli: &Path, home: &Path, args: &[&str]) -> Option<serde_json::Value> {
        let operator_home = self.operator_home(home)?;
        let output = Command::new(cli)
            .args(args)
            .env("MYRLET_HOME", &operator_home)
            .env("MYRLET_HUB_URL", &self.hub_url)
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .env_remove("MYRLET_ADMIN_TOKEN")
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

    /// The instance's operator credential home once bootstrapped (test accessor).
    pub(crate) fn operator_home_for_test(&self) -> Option<PathBuf> {
        self.operator_home(&self.home)
    }

    /// The operator credential home for this instance, or `None` before the entrypoint
    /// has bootstrapped its Admin credential.
    ///
    /// The entrypoint keeps its Admin CLI credential in the root-only `MYRLET_ADMIN_HOME`
    /// (under the test's disposable tree here). This fixture copies it into a separate
    /// operator home so a test can never disturb the entrypoint's own copy, exactly as a
    /// remote operator's `myrlet login` produces an independent credential.
    fn operator_home(&self, home: &Path) -> Option<PathBuf> {
        let source = home.join("operator-home").join("credentials.json");
        let operator_home = home.join("operator-home");
        let target = operator_home.join("credentials.json");
        if !target.exists() {
            let bytes = std::fs::read(&source).ok()?;
            protocol::ensure_private_dir(&operator_home).expect("operator home");
            std::fs::write(&target, bytes).expect("write operator credential");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600))
                    .expect("operator credential mode");
            }
        }
        Some(operator_home)
    }

    /// Poll until `probe` returns a value, feeding it a CLI runner that returns `None`
    /// while the Hub is still starting.
    pub(crate) fn poll<T>(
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
    pub(crate) fn terminate(&mut self) -> Option<ExitStatus> {
        self.terminate_with_grace(Duration::from_secs(10))
    }

    /// Send SIGTERM to the entrypoint, then force-kill its process group after the grace
    /// period. This function is deliberately best-effort so Drop can call it while unwinding.
    pub(crate) fn terminate_with_grace(&mut self, grace_period: Duration) -> Option<ExitStatus> {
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
    pub(crate) fn stop(&mut self) {
        let status = self.terminate().expect("entrypoint still running");
        assert!(
            status.success(),
            "a SIGTERM shutdown exits cleanly: {status}"
        );
    }
}

/// Enroll and pair one extra Worker against the entrypoint's Hub, returning its id.
///
/// Uses the Admin CLI to issue a code and the same CLI to pair into its own home, so
/// it never shares the entrypoint's identity.
pub(crate) fn enroll_extra_worker(entry: &Entrypoint, cli: &Path, other_home: &Path) -> String {
    let issued = {
        // The extra Worker's own home carries no Admin credential; enroll with the
        // entrypoint's operator credential, then pair into the other home.
        let operator_home = entry
            .operator_home_for_test()
            .expect("entrypoint bootstrapped its Admin credential");
        let operator_home = operator_home.as_path();
        let output = Command::new(cli)
            .args(["--json", "enroll"])
            .env("MYRLET_HOME", operator_home)
            .env("MYRLET_HUB_URL", &entry.hub_url)
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .env_remove("MYRLET_ADMIN_TOKEN")
            .stdin(Stdio::null())
            .output()
            .expect("run myrlet enroll");
        assert!(
            output.status.success(),
            "enroll failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice::<serde_json::Value>(&output.stdout).expect("enroll json")
    };
    let code = issued["enrollmentCode"].as_str().expect("enrollment code");
    let mut child = Command::new(cli)
        .args(["pair", "--hub-url", &entry.hub_url])
        .env("MYRLET_HOME", other_home)
        .env_remove("MYRLET_CREDENTIAL_MODE")
        .env_remove("MYRLET_ADMIN_TOKEN")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run myrlet pair");
    writeln!(child.stdin.take().expect("pair stdin"), "{code}").expect("write pairing code");
    let output = child.wait_with_output().expect("wait for myrlet pair");
    assert!(
        output.status.success(),
        "myrlet pair failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let creds = std::fs::read_to_string(other_home.join("worker/credentials.json"))
        .expect("other worker credentials");
    let parsed: serde_json::Value = serde_json::from_str(&creds).expect("credentials json");
    parsed["credentials"]["workerId"]
        .as_str()
        .expect("workerId")
        .to_owned()
}

impl Drop for Entrypoint {
    fn drop(&mut self) {
        // Drop must never panic: it can run during an existing panic unwind. Allow a short
        // graceful window, then terminate the whole isolated group on a best-effort basis.
        let _ = self.terminate_with_grace(Duration::from_secs(1));
    }
}

/// A temporary directory plus per-instance log paths inside it.
pub(crate) struct Fixture {
    directory: tempfile::TempDir,
}

impl Fixture {
    pub(crate) fn new() -> Self {
        Self {
            directory: tempfile::tempdir().expect("temp dir"),
        }
    }

    pub(crate) fn home(&self) -> PathBuf {
        let home = self.directory.path().join("home");
        ensure_private_dir(&home).expect("create home");
        home
    }

    pub(crate) fn path(&self, name: &str) -> PathBuf {
        self.directory.path().join(name)
    }

    pub(crate) fn start(
        &self,
        hub: &Path,
        worker: &Path,
        cli: &Path,
        home: &Path,
        bind: &str,
        log_name: &str,
    ) -> Entrypoint {
        self.start_with_boundary((hub, worker, cli), home, bind, log_name, Some("shared"))
    }

    /// Start the entrypoint with an explicit, or deliberately absent, boundary opt-in.
    ///
    /// The all-in-one image always shares one data root, so `None` here models an operator
    /// who never acknowledged that risk and expects a refused startup.
    pub(crate) fn start_with_boundary(
        &self,
        binaries: (&Path, &Path, &Path),
        home: &Path,
        bind: &str,
        log_name: &str,
        boundary: Option<&str>,
    ) -> Entrypoint {
        self.start_with_env(binaries, home, bind, log_name, boundary, &[])
    }

    /// Start the entrypoint with explicit environment overrides after the fixture clears the
    /// inherited CLI selectors that would otherwise make the tests depend on the caller's env.
    pub(crate) fn start_with_env(
        &self,
        binaries: (&Path, &Path, &Path),
        home: &Path,
        bind: &str,
        log_name: &str,
        boundary: Option<&str>,
        envs: &[(&str, &str)],
    ) -> Entrypoint {
        // The test chooses the port by writing `hub/hub.yaml` before the entrypoint starts;
        // that file is the Hub's only bind-address source, so the entrypoint never has to
        // invent one (and never reads a bind environment variable).
        crate::harness::write_hub_yaml(home, bind.rsplit(':').next().unwrap().parse().unwrap());
        Entrypoint::start(binaries, home, bind, &self.path(log_name), boundary, envs)
    }
}

/// Poll until the single local Worker is online, approved, and reporting its inventory;
/// return its id.
pub(crate) fn wait_worker_approved(
    entry: &Entrypoint,
    cli: &Path,
    home: &Path,
    what: &str,
) -> String {
    let (_, id) = entry.poll(cli, home, what, Duration::from_secs(60), |run| {
        let list = run(&["--json", "list", "workers"])?;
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
pub(crate) fn submit_shell_task(
    entry: &Entrypoint,
    cli: &Path,
    home: &Path,
    key: &str,
) -> Option<String> {
    let created = entry.cli(
        cli,
        home,
        &[
            "--json",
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
