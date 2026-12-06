//! Worker execution-boundary guard at the process boundary: a Worker whose `MYRLET_HOME` also
//! holds Hub state refuses to start without the explicit `shared` opt-in, and the setup and
//! diagnostic subcommands stay available
//! (`authorization.md#non-invasive-harness-boundary-explicitly-no-sandbox`).
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Output, Stdio};
use std::time::{Duration, Instant};

use myrlet_protocol::{ensure_private_dir, write_private_file_atomic, MyrletHome};

use crate::support;

/// The execution-boundary variable every invocation controls explicitly, so the ambient
/// environment can never decide a test's outcome.
const ENV_BOUNDARY: &str = "MYRLET_WORKER_EXECUTION_BOUNDARY";
/// Bound for a daemon to reach its control socket or to exit.
const BOUND: Duration = Duration::from_secs(10);

/// Run a one-shot Worker subcommand with the boundary variable controlled explicitly.
fn run_worker(home: &Path, args: &[&str], boundary: Option<&str>) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_worker"));
    command
        .args(args)
        .env("MYRLET_HOME", home)
        .env_remove(ENV_BOUNDARY)
        .stdin(Stdio::null());
    if let Some(value) = boundary {
        command.env(ENV_BOUNDARY, value);
    }
    command.output().expect("run the worker binary")
}

/// Write the private `worker.yaml` and a stored credential a Worker needs to reach a normal
/// daemon start, so the start-path tests observe the guard rather than a missing credential.
fn write_startable_home(home: &MyrletHome) {
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    let yaml =
        "hub: http://127.0.0.1:1\nslots: 0\nexecutors:\n  - kind: process\n    path: /bin/true\n";
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("worker.yaml");
    let credentials = format!(
        r#"{{"hubId":"hub_stub","workerId":"{}","credential":"{}"}}"#,
        support::WORKER_ID,
        support::CREDENTIAL
    );
    write_private_file_atomic(&home.worker_credentials(), credentials.as_bytes())
        .expect("credentials.json");
}

/// Create one canonical Hub-owned marker under the Worker's data root.
fn seed_hub_marker(home: &MyrletHome, marker: fn(&MyrletHome) -> PathBuf) {
    let path = marker(home);
    std::fs::create_dir_all(path.parent().expect("marker parent")).expect("hub dir");
    std::fs::write(path, b"").expect("hub marker");
}

fn combined(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

/// A spawned daemon, SIGTERM-ed on request and SIGKILL-ed and reaped on drop.
struct Daemon {
    child: Child,
    stderr: PathBuf,
}

impl Daemon {
    /// Spawn the daemon with its stderr captured to `log`, the boundary variable controlled.
    fn spawn(home: &Path, log: &Path, boundary: Option<&str>) -> Self {
        let stderr = std::fs::File::create(log).expect("create daemon stderr log");
        let mut command = Command::new(env!("CARGO_BIN_EXE_worker"));
        command
            .env("MYRLET_HOME", home)
            .env_remove(ENV_BOUNDARY)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(stderr);
        if let Some(value) = boundary {
            command.env(ENV_BOUNDARY, value);
        }
        Self {
            child: command.spawn().expect("spawn the worker daemon"),
            stderr: log.to_path_buf(),
        }
    }

    /// Wait until the control socket this Worker binds after startup appears.
    fn wait_started(&mut self, socket: &Path) {
        let deadline = Instant::now() + BOUND;
        while !socket.exists() {
            assert!(
                self.child.try_wait().expect("poll the daemon").is_none(),
                "the Worker exited before binding {}: {}",
                socket.display(),
                std::fs::read_to_string(&self.stderr).unwrap_or_default()
            );
            assert!(Instant::now() < deadline, "the Worker never started");
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Send SIGTERM and require a clean exit within [`BOUND`].
    fn terminate(&mut self) -> ExitStatus {
        // SAFETY: kill takes a PID and a signal; it dereferences nothing.
        let killed = unsafe { libc::kill(self.child.id() as libc::pid_t, libc::SIGTERM) };
        assert_eq!(killed, 0, "send SIGTERM");
        let deadline = Instant::now() + BOUND;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().expect("poll the daemon") {
                return status;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the Worker did not exit within {BOUND:?}");
    }

    fn stderr(&self) -> String {
        std::fs::read_to_string(&self.stderr).unwrap_or_default()
    }

    /// Wait for the daemon to exit within `limit` and return its status.
    fn wait_exit_within(&mut self, limit: Duration) -> ExitStatus {
        let deadline = Instant::now() + limit;
        while Instant::now() < deadline {
            if let Some(status) = self.child.try_wait().expect("poll the daemon") {
                return status;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!(
            "the Worker did not exit within {limit:?}: {}",
            self.stderr()
        );
    }

    /// Whether the daemon is still running after `window`.
    fn wait_running(&mut self, window: Duration) -> bool {
        let deadline = Instant::now() + window;
        while Instant::now() < deadline {
            if self.child.try_wait().expect("poll the daemon").is_some() {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        true
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Start a stub Hub and pair the real binary to it, so a daemon start can succeed.
async fn paired_home(hub: &support::StubHub) -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    write_startable_home(&home);
    write_private_file_atomic(&home.worker_config(), config_for(&hub.url).as_bytes())
        .expect("worker.yaml");
    (directory, home)
}

/// A `worker.yaml` pointing at the stub Hub with one idle Slot.
fn config_for(hub_url: &str) -> String {
    format!("hub: {hub_url}\nslots: 1\nexecutors:\n  - kind: process\n    path: /bin/true\n")
}

#[tokio::test(flavor = "multi_thread")]
async fn a_standalone_worker_starts_without_the_variable() {
    let mut hub = support::start().await;
    let (directory, home) = paired_home(&hub).await;

    let mut daemon = Daemon::spawn(directory.path(), &directory.path().join("stderr.log"), None);
    hub.complete_handshake().await;
    daemon.wait_started(&home.worker_control_socket());
    assert!(daemon.terminate().success(), "a clean SIGTERM shutdown");
    assert!(
        !daemon.stderr().contains("Co-located Hub"),
        "a standalone Worker needs no configuration and warns about nothing"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_standalone_worker_with_an_explicit_shared_value_still_warns_about_nothing() {
    let mut hub = support::start().await;
    let (directory, home) = paired_home(&hub).await;

    let mut daemon = Daemon::spawn(
        directory.path(),
        &directory.path().join("stderr.log"),
        Some("shared"),
    );
    hub.complete_handshake().await;
    daemon.wait_started(&home.worker_control_socket());
    assert!(daemon.terminate().success(), "a clean SIGTERM shutdown");
    let message = daemon.stderr();
    assert!(
        !message.contains("Co-located Hub"),
        "a standalone Worker is never warned about a co-located Hub, even with `shared`: {message}"
    );
}

#[test]
fn a_shared_data_root_is_refused_without_the_opt_in() {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    write_startable_home(&home);
    write_private_file_atomic(
        &home.worker_config(),
        config_for("http://127.0.0.1:1").as_bytes(),
    )
    .expect("worker.yaml");
    seed_hub_marker(&home, MyrletHome::hub_database);

    let output = run_worker(directory.path(), &[], None);
    assert!(!output.status.success(), "the Worker must fail closed");
    let message = combined(&output);
    assert!(
        message.contains("SECURITY ERROR: Co-located Hub detected."),
        "{message}"
    );
    assert!(
        message.contains("MYRLET_WORKER_EXECUTION_BOUNDARY=shared"),
        "{message}"
    );
    assert!(
        !home.worker_control_socket().exists(),
        "a refused Worker never reaches its control socket"
    );
}

#[test]
fn an_empty_value_is_refused_like_unset() {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    write_startable_home(&home);
    write_private_file_atomic(
        &home.worker_config(),
        config_for("http://127.0.0.1:1").as_bytes(),
    )
    .expect("worker.yaml");
    seed_hub_marker(&home, MyrletHome::hub_artifacts_dir);

    let output = run_worker(directory.path(), &[], Some(""));
    assert!(!output.status.success(), "an empty value is not consent");
    assert!(combined(&output).contains("SECURITY ERROR"));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_shared_opt_in_starts_and_warns() {
    let mut hub = support::start().await;
    let (directory, home) = paired_home(&hub).await;
    seed_hub_marker(&home, MyrletHome::hub_lock);

    let mut daemon = Daemon::spawn(
        directory.path(),
        &directory.path().join("stderr.log"),
        Some("shared"),
    );
    hub.complete_handshake().await;
    daemon.wait_started(&home.worker_control_socket());
    assert!(daemon.terminate().success(), "a clean SIGTERM shutdown");
    let message = daemon.stderr();
    assert!(
        message.contains("SECURITY WARNING: Co-located Hub detected"),
        "the opt-in warns: {message}"
    );
    assert!(
        !message.contains("SECURITY ERROR"),
        "the opt-in allows startup: {message}"
    );
}

#[test]
fn an_unsupported_value_is_a_configuration_error() {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    write_startable_home(&home);
    write_private_file_atomic(
        &home.worker_config(),
        config_for("http://127.0.0.1:1").as_bytes(),
    )
    .expect("worker.yaml");

    for value in ["isolated", "Shared", "yes"] {
        let output = run_worker(directory.path(), &[], Some(value));
        assert!(!output.status.success(), "{value:?} is never consent");
        let message = combined(&output);
        assert!(
            message.contains("only `shared` is accepted"),
            "{value:?}: {message}"
        );
    }
}

#[test]
fn setup_and_diagnostic_commands_ignore_the_shared_data_root() {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    write_startable_home(&home);
    write_private_file_atomic(
        &home.worker_config(),
        config_for("http://127.0.0.1:1").as_bytes(),
    )
    .expect("worker.yaml");
    seed_hub_marker(&home, MyrletHome::hub_database);

    // `check-config` validates the file and never reaches the guard.
    let checked = run_worker(directory.path(), &["check-config"], None);
    assert!(
        checked.status.success(),
        "check-config must stay available: {}",
        combined(&checked)
    );

    // `pair` keeps its own behavior: it advances to the pairing stage instead of refusing on
    // the shared data root, and fails only for its own reason (no enrollment code).
    let paired = run_worker(
        directory.path(),
        &["pair", "--hub-url", "http://127.0.0.1:1"],
        None,
    );
    assert!(
        !paired.status.success(),
        "pair fails without an enrollment code"
    );
    let message = combined(&paired);
    assert!(
        !message.contains("Co-located Hub"),
        "pair is unaffected by the execution-boundary guard: {message}"
    );
}

/// A data root that gains a Hub footprint while the Worker is connecting must still refuse
/// to become operational without the explicit consent.
///
/// Startup resolves the boundary, then opens the Hub connection, and re-applies the rule
/// before the first authenticated session is served. The Hub appears here after the Worker's
/// first check but before `hub.welcome`, which is exactly the ordering the race needs.
#[tokio::test(flavor = "multi_thread")]
async fn a_hub_footprint_that_appears_during_startup_refuses_the_session() {
    let mut hub = support::start().await;
    let (directory, home) = paired_home(&hub).await;

    // The Worker starts with no footprint and passes its first check, then blocks on the
    // handshake until the stub deliberately answers.
    let mut daemon = Daemon::spawn(directory.path(), &directory.path().join("stderr.log"), None);
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");

    // The Hub now materializes under the same `.` data root.
    seed_hub_marker(&home, MyrletHome::hub_database);
    hub.send_frame(support::welcome_frame());

    let status = daemon.wait_exit_within(Duration::from_secs(10));
    assert!(
        !status.success(),
        "a shared root discovered before the first welcome must fail startup"
    );
    let message = daemon.stderr();
    assert!(
        message.contains("SECURITY ERROR: Co-located Hub detected."),
        "the refusal names the co-located Hub: {message}"
    );
    assert!(
        !home.worker_control_socket().exists(),
        "the refused Worker never exposes its control channel"
    );
}

/// The first authenticated session is a startup requirement, not a retrying background task.
#[tokio::test(flavor = "multi_thread")]
async fn an_unavailable_hub_fails_startup_without_exposing_readiness() {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    write_startable_home(&home);
    write_private_file_atomic(
        &home.worker_config(),
        config_for("http://127.0.0.1:1").as_bytes(),
    )
    .expect("worker.yaml");

    let mut daemon = Daemon::spawn(directory.path(), &directory.path().join("stderr.log"), None);
    let status = daemon.wait_exit_within(Duration::from_secs(10));
    assert!(!status.success(), "an unavailable Hub must exit non-zero");
    assert!(
        !home.worker_control_socket().exists(),
        "no control socket is exposed before the first session"
    );
    let tasks = std::fs::read_dir(home.worker_tasks_dir())
        .map(|entries| entries.count())
        .unwrap_or(0);
    assert_eq!(tasks, 0, "no Task execution starts without a Hub");
}

/// A mismatched Hub identity is a fatal startup failure, exactly as it is later.
#[tokio::test(flavor = "multi_thread")]
async fn a_mismatched_hub_identity_fails_startup() {
    let mut hub = support::start().await;
    let (directory, _home) = paired_home(&hub).await;

    let mut daemon = Daemon::spawn(directory.path(), &directory.path().join("stderr.log"), None);
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::wrong_hub_welcome());

    let status = daemon.wait_exit_within(Duration::from_secs(10));
    assert!(!status.success(), "a mismatched Hub must exit non-zero");
    let message = daemon.stderr();
    assert!(
        message.contains("hub_other"),
        "the failure names the mismatched Hub: {message}"
    );
}

/// After the first session, a disconnect keeps the process alive and it reconnects.
#[tokio::test(flavor = "multi_thread")]
async fn a_runtime_disconnect_keeps_the_worker_and_it_reconnects() {
    let mut hub = support::start().await;
    let (directory, home) = paired_home(&hub).await;

    let mut daemon = Daemon::spawn(directory.path(), &directory.path().join("stderr.log"), None);
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        1_000,
    ));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let frame = hub.next_frame().await;
        if frame["kind"] == "worker.heartbeat" {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the first session was never served"
        );
    }

    // Ordinary transport loss: the daemon must survive and reconnect, not exit.
    hub.abort();
    assert!(
        daemon.wait_running(Duration::from_secs(2)),
        "a runtime disconnect must not terminate the Worker"
    );
    assert!(
        home.worker_control_socket().exists(),
        "the running Worker keeps its control channel across the disconnect"
    );
    assert!(daemon.terminate().success(), "a clean SIGTERM shutdown");
}
