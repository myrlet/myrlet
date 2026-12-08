//! Shared cross-process harness: real binaries, spawned daemons, a loopback Hub, and a
//! `myrlet` CLI bound to one disposable home.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub(crate) const ADMIN_TOKEN: &str = "e2e-secret";

/// RAII wrapper so a panicking test never leaks a daemon process.
pub(crate) struct ChildGuard(pub Child);
impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub(crate) fn binaries() -> (PathBuf, PathBuf, PathBuf) {
    let hub = PathBuf::from(env!("CARGO_BIN_EXE_hub"));
    let dir = hub.parent().expect("bin dir");
    let worker = dir.join(format!("worker{}", std::env::consts::EXE_SUFFIX));
    let cli = dir.join(format!("myrlet{}", std::env::consts::EXE_SUFFIX));
    assert!(
        worker.exists() && cli.exists(),
        "build the workspace binaries first"
    );

    // Cargo does not guarantee the link order of these bins, and `cargo test -p myrlet-hub`
    // may relink only `hub` while leaving an already-current Worker/CLI alone. Allow that
    // same-build skew, but reject binaries left over from an earlier session. A stale
    // Worker/CLI silently invalidates every cross-process scenario.
    const SAME_BUILD_SKEW: Duration = Duration::from_secs(600);
    let hub_built = built_at(&hub);
    for binary in [&worker, &cli] {
        let built = built_at(binary);
        assert!(
            built + SAME_BUILD_SKEW >= hub_built,
            "{} is older than hub ({} < {}); build the workspace first with \
             `cargo build --workspace --bins`",
            binary.display(),
            format_timestamp(built),
            format_timestamp(hub_built),
        );
    }
    (hub, worker, cli)
}

/// The modification time of a built binary, used to detect a stale workspace build.
fn built_at(path: &Path) -> std::time::SystemTime {
    std::fs::metadata(path)
        .and_then(|metadata| metadata.modified())
        .unwrap_or_else(|error| panic!("read mtime of {}: {error}", path.display()))
}

/// Format a timestamp for the stale-binary diagnostic.
fn format_timestamp(time: std::time::SystemTime) -> String {
    time.duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| format!("{}.{:03}s", elapsed.as_secs(), elapsed.subsec_millis()))
        .unwrap_or_else(|_| "before the Unix epoch".to_owned())
}

/// A loopback port no live probe has handed out in this test process yet.
///
/// Binding `127.0.0.1:0` and dropping the listener frees the port immediately, so the
/// kernel may hand the same ephemeral port to a sibling test running in parallel before a
/// daemon binds it. Remembering the ports already issued keeps concurrent tests distinct;
/// the kernel's own ephemeral rotation does the rest.
pub(crate) fn free_port() -> u16 {
    use std::collections::HashSet;
    use std::sync::Mutex;

    static ISSUED: Mutex<Option<HashSet<u16>>> = Mutex::new(None);
    let mut issued = ISSUED.lock().unwrap_or_else(|poison| poison.into_inner());
    let issued = issued.get_or_insert_with(HashSet::new);
    loop {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind port");
        let port = listener.local_addr().expect("addr").port();
        drop(listener);
        if issued.insert(port) {
            return port;
        }
    }
}

/// The full Task record returned by `show` (or the bare record when nested).
pub(crate) fn record(value: &serde_json::Value) -> Option<&serde_json::Value> {
    value.get("task").filter(|task| task.get("id").is_some())
}

/// A `myrlet` CLI bound to one home directory and hub URL.
pub(crate) struct Cli<'a> {
    pub(crate) bin: &'a Path,
    pub(crate) home: &'a Path,
    pub(crate) hub_url: &'a str,
}

pub(crate) fn cli<'a>(bin: &'a Path, home: &'a Path, hub_url: &'a str) -> Cli<'a> {
    Cli { bin, home, hub_url }
}

impl Cli<'_> {
    /// Run a subcommand, asserting a clean exit, and parse its stdout JSON.
    pub(crate) fn run(&self, args: &[&str]) -> serde_json::Value {
        let output = Command::new(self.bin)
            .args(args)
            .env("MYRLET_HOME", self.home)
            .env("MYRLET_HUB_URL", self.hub_url)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .stdin(Stdio::null())
            .output()
            .expect("run myrlet cli");
        assert!(
            output.status.success(),
            "myrlet {args:?} exited with {}\nstdout: {}\nstderr: {}",
            output.status,
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).expect("cli stdout is json")
    }

    /// Run a subcommand without asserting success, returning its complete output.
    pub(crate) fn try_run(&self, args: &[&str]) -> std::process::Output {
        Command::new(self.bin)
            .args(args)
            .env("MYRLET_HOME", self.home)
            .env("MYRLET_HUB_URL", self.hub_url)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .stdin(Stdio::null())
            .output()
            .expect("run myrlet cli")
    }
}

/// Run a foreground `worker` subcommand, asserting a clean exit.
pub(crate) fn run_worker(worker: &Path, home: &Path, args: &[&str]) {
    let output = Command::new(worker)
        .args(args)
        .env("MYRLET_HOME", home)
        .stdout(Stdio::null())
        .output()
        .expect("run worker");
    assert!(
        output.status.success(),
        "worker {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Retry `probe` until it yields a value or `limit` elapses.
pub(crate) fn poll<T>(what: &str, limit: Duration, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Some(value) = probe() {
            return value;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    panic!("timed out waiting for {what}");
}

/// Send `SIGTERM` to a daemon without waiting for it to exit.
pub(crate) fn terminate(child: &Child) {
    let pid = child.id();
    // SAFETY: kill takes a process ID and a signal; it does not dereference pointers.
    let killed = unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
    assert_eq!(killed, 0, "send SIGTERM to {pid}");
}

/// Wait for a daemon to exit cleanly within `limit`.
pub(crate) fn wait_clean_exit(child: &mut Child, name: &str, limit: Duration) {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        if let Some(exit) = child.try_wait().expect("try_wait") {
            assert!(exit.success(), "{name} exited uncleanly: {exit}");
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("{name} did not exit within {limit:?}");
}

/// Send `SIGTERM` to a daemon and require a clean exit within 5s.
pub(crate) fn shutdown(child: &mut Child, name: &str) {
    terminate(child);
    wait_clean_exit(child, name, Duration::from_secs(5));
}

/// The explicit execution-boundary acknowledgement a Worker sharing a home with its Hub needs.
///
/// Every scenario in this suite runs a Hub and a Worker on one home, so its Worker daemon
/// carries this pair; the guard's own behavior is covered by the Worker suite.
pub(crate) const SHARED_BOUNDARY: (&str, &str) = ("MYRLET_WORKER_EXECUTION_BOUNDARY", "shared");

/// Spawn a long-running daemon with detached output, guarded against leaks.
pub(crate) fn spawn_daemon(bin: &Path, envs: &[(&str, &str)]) -> ChildGuard {
    let mut command = Command::new(bin);
    command
        .envs(envs.iter().copied())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    ChildGuard(command.spawn().expect("spawn daemon"))
}

/// Poll `/v1/health` until it answers `200 OK`.
pub(crate) async fn wait_healthy(url: &str) {
    let health = format!("{url}/v1/health");
    let client = reqwest::Client::new();
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        if client
            .get(&health)
            .send()
            .await
            .is_ok_and(|response| response.status().is_success())
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the hub never became healthy at {health}");
}

/// Start a real hub on an ephemeral port and wait until it is healthy.
pub(crate) async fn start_hub(hub: &Path, home: &Path) -> (ChildGuard, String) {
    let (guard, port) = start_hub_retrying(hub, home).await;
    (guard, hub_url(port))
}

pub(crate) fn hub_url(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// Start a real Hub on a freshly chosen port, retrying a lost race for that port.
///
/// A port `free_port` just released can be claimed before the Hub binds it: an unrelated
/// concurrent bind, or the kernel reusing it for another test's outgoing connection. The
/// Hub then exits with `Address already in use`, which is a harness collision rather than
/// a Hub failure. Retrying on a new port keeps the scenario honest; the returned port is
/// the one the Hub actually holds, so a restart can reuse it.
pub(crate) async fn start_hub_retrying(hub: &Path, home: &Path) -> (ChildGuard, u16) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let port = free_port();
        match try_start_hub_on_port(hub, home, port, Duration::from_secs(10)).await {
            Some(guard) => return (guard, port),
            None if Instant::now() < deadline => continue,
            None => panic!("the hub never bound a loopback port within 30s"),
        }
    }
}

/// Start a real hub on an already-chosen port, so a restart can reuse the same URL.
///
/// This is for a restart of a Hub this same test already started; a first start uses
/// [`start_hub_retrying`] so a lost port race is retried instead of failing.
pub(crate) async fn start_hub_on_port(hub: &Path, home: &Path, port: u16) -> ChildGuard {
    try_start_hub_on_port(hub, home, port, Duration::from_secs(10))
        .await
        .unwrap_or_else(|| panic!("hub never healthy at {}/v1/health", hub_url(port)))
}

/// Spawn one Hub and wait for health; `None` when it exited or never answered in time.
///
/// The guard is dropped on failure, so a Hub that could not bind is reaped rather than
/// leaked before the caller retries.
async fn try_start_hub_on_port(
    hub: &Path,
    home: &Path,
    port: u16,
    limit: Duration,
) -> Option<ChildGuard> {
    let url = format!("http://127.0.0.1:{port}");
    let env_home = home.to_str().expect("utf-8 home");
    // The bind address comes from `hub/hub.yaml` alone; environment variables never
    // override it.
    write_hub_yaml(home, port);
    // Seed before the Hub opens the database so its single writer never races a second
    // connection. The seed is an ordinary revocable Admin credential.
    if !home.join("hub").join("hub.sqlite").exists() {
        seed_admin_credential(home);
        write_admin_credentials_file(home, home, &url);
    }
    let mut guard = spawn_daemon(hub, &[("MYRLET_HOME", env_home)]);
    let health = format!("{url}/v1/health");
    let client = reqwest::Client::new();
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        // A Hub that already exited (busy port, unreadable home) can never get healthy.
        if guard.0.try_wait().ok().flatten().is_some() {
            return None;
        }
        if client
            .get(&health)
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
        {
            return Some(guard);
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    None
}

/// Seed one Admin CLI credential into a fresh Hub data root before the Hub starts and
/// write the matching operator credential file at its root.
///
/// This models the trusted-operator precondition of a fresh local Hub: the entrypoint or
/// operator already holds one revocable Admin CLI credential. The all-in-one fixture uses
/// it because Local Root requires UID 0, which an unprivileged test process cannot claim.
pub(crate) fn prepare_seeded_home(home: &Path, hub_url: &str) {
    seed_admin_credential(home);
    write_admin_credentials_file(home, home, hub_url);
}

/// Seed one Admin CLI credential into a fresh Hub data root before the Hub starts.
///
/// The production bootstrap is `myrlet login` plus Local Root approval over
/// `hub/admin.sock`; Local Root accepts only UID 0, and the cross-process suite runs as an
/// ordinary user. This precondition therefore inserts an ordinary revocable credential row
/// of exactly the kind Device Authorization issues. The full Device Authorization and Local
/// Root round trips are covered by the store, API, and CLI suites. The row is inserted with
/// plain SQL so this synchronous helper never has to drive the store's async facade.
fn seed_admin_credential(home: &Path) {
    use myrlet_protocol::MyrletHome;
    let resolved = MyrletHome::resolve(Some(home)).expect("resolve home");
    myrlet_store::HubStore::seed_admin_credential_on_disk(
        &resolved.hub_database(),
        "adm_e2e_seed",
        ADMIN_TOKEN,
    )
    .expect("seed admin credential");
}

/// Read the seeded Hub's stable `hubId` without starting it.
fn seeded_hub_id(home: &Path) -> String {
    use myrlet_protocol::MyrletHome;
    let resolved = MyrletHome::resolve(Some(home)).expect("resolve home");
    let conn = rusqlite::Connection::open(resolved.hub_database()).expect("open hub database");
    conn.query_row(
        "SELECT hub_id FROM hub_settings WHERE singleton = 1",
        [],
        |row| row.get::<_, String>(0),
    )
    .expect("read hub id")
}

/// Bootstrap one Admin CLI credential for an operator home over the Hub's local Root
/// socket, exactly as a remote operator would: `login` plus `approve device:… --local`.
#[allow(dead_code)]
pub(crate) fn bootstrap_operator_credential(operator_home: &Path, hub_home: &Path, hub_url: &str) {
    let cli = binaries_myrlet();
    let mut login = Command::new(&cli)
        .args(["login"])
        .env("MYRLET_HOME", operator_home)
        .env("MYRLET_HUB_URL", hub_url)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("start auth login");
    // Read the request ID line from the login CLI's stdout without blocking forever.
    let stdout = login.stdout.take().expect("login stdout");
    let reader = BufReader::new(stdout);
    let mut request_id = None;
    for line in reader.lines().map_while(Result::ok) {
        if let Some(rest) = line.strip_prefix("  Request ID:  ") {
            request_id = Some(rest.trim().to_string());
            break;
        }
    }
    let Some(request_id) = request_id else {
        let _ = login.kill();
        let _ = login.wait();
        panic!("auth login did not print a request ID");
    };
    let approved = Command::new(&cli)
        .args(["approve", &format!("device:{request_id}"), "--local"])
        .env("MYRLET_HOME", hub_home)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("approve device request");
    assert!(approved.success(), "Local Root approval failed");
    let status = login.wait().expect("login exit");
    assert!(status.success(), "auth login did not complete");
}

/// The `myrlet` CLI next to the test's `hub` binary.
#[allow(dead_code)]
fn binaries_myrlet() -> PathBuf {
    let hub = PathBuf::from(env!("CARGO_BIN_EXE_hub"));
    hub.parent()
        .expect("bin dir")
        .join(format!("myrlet{}", std::env::consts::EXE_SUFFIX))
}

/// Write an operator's stored Admin credential for the Hub rooted at `hub_home`.
///
/// The operator home may be anywhere; the Hub ID is read from the Hub's own data root.
#[allow(dead_code)]
pub(crate) fn write_admin_cli_credential(home: &Path, hub_home: &Path, hub_url: &str) {
    write_admin_credentials_file(home, hub_home, hub_url);
}

/// Write the operator's stored Admin credential file (`0600`) for the seeded credential.
fn write_admin_credentials_file(home: &Path, hub_home: &Path, hub_url: &str) {
    let record = serde_json::json!({
        "hubId": seeded_hub_id(hub_home),
        "hubOrigin": hub_url,
        "credentialId": "adm_e2e_seed",
        "token": ADMIN_TOKEN,
    });
    let bytes = serde_json::to_vec_pretty(&record).expect("encode credentials");
    write_private(&home.join("credentials.json"), &bytes);
}

/// Write a private (`0600`) file.
fn write_private(path: &Path, bytes: &[u8]) {
    std::fs::write(path, bytes).expect("write private file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))
            .expect("private file mode");
    }
}

/// Write the Hub's private `hub/hub.yaml`, the only source of its bind address.
pub(crate) fn write_hub_yaml(home: &Path, port: u16) {
    write_hub_yaml_with(home, port, "");
}

/// Write `hub/hub.yaml` with extra top-level settings such as a shorter shutdown bound.
pub(crate) fn write_hub_yaml_with(home: &Path, port: u16, extra: &str) {
    let hub_dir = home.join("hub");
    std::fs::create_dir_all(&hub_dir).expect("create hub dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hub_dir, std::fs::Permissions::from_mode(0o700))
            .expect("private hub dir");
    }
    let path = hub_dir.join("hub.yaml");
    std::fs::write(&path, format!("bindAddr: 127.0.0.1:{port}\n{extra}")).expect("write hub.yaml");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("private hub.yaml");
    }
}

/// Write an executable helper script (`0700`) and return its path.
///
/// Only the `process` Executor takes `args`, so a scenario that needs a second, long-running
/// Executor kind points a Harness CLI kind at one of these scripts: the Worker still passes
/// the kind's documented invocation, which the script simply ignores.
pub(crate) fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    std::fs::create_dir_all(dir).expect("create script dir");
    let path = dir.join(name);
    std::fs::write(&path, body).expect("write script");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700))
            .expect("make script executable");
    }
    path
}

/// Register a name in the Hub's Admin-managed Capability list.
///
/// A Task whose `requiredCapabilities` names anything outside that list is rejected with
/// `400 InvalidInput`, so every capability a scenario submits must be registered first
/// (`authorization.md#capability-list`). The registration is idempotent for the scenario:
/// a duplicate name is a usage error the caller must fix, not a race.
pub(crate) fn register_capability(cli: &Cli<'_>, name: &str) {
    let added = cli.run(&[
        "--json",
        "create",
        &format!("capability:{name}"),
        "--description",
        "cross-process e2e fixture",
    ]);
    assert_eq!(
        added["capability"]["name"], name,
        "capability {name} is registered: {added}"
    );
}

/// Enroll a fresh Worker and pair the real binary with its one-shot code.
pub(crate) fn enroll_and_pair(cli: &Cli<'_>, worker: &Path, home: &Path, hub_url: &str) {
    let enrolled = cli.run(&["--json", "enroll"]);
    let code = enrolled["enrollmentCode"].as_str().expect("code");
    let mut child = Command::new(worker)
        .args(["pair", "--hub-url", hub_url])
        .env("MYRLET_HOME", home)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run worker pair");
    writeln!(child.stdin.take().expect("pair stdin"), "{code}").expect("write pairing code");
    let output = child.wait_with_output().expect("wait for worker pair");
    assert!(
        output.status.success(),
        "worker pair failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Write `worker.yaml` owner-only, the mode the Worker's path vetting requires.
pub(crate) fn worker_json(cli: &Cli<'_>) -> serde_json::Value {
    cli.run(&["--json", "list", "workers"])["workers"][0].clone()
}

/// Whether the single Worker is online right now.
///
/// Connectivity is Hub memory, so there is no connection epoch to compare across a
/// reconnect.
pub(crate) fn online(cli: &Cli<'_>) -> Option<()> {
    worker_json(cli)["online"].as_bool()?.then_some(())
}

/// Number of durably registered Tasks (`worker/tasks/<taskId>/task.json`).
pub(crate) fn registered_task_count(dir: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("task.json").is_file())
        .count()
}
