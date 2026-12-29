//! Shared cross-process harness: real binaries, spawned daemons, a loopback Hub, and a
//! `myrlet` CLI bound to one disposable home.

use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::Message as WsMessage;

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

    // Cargo does not guarantee the link order of these bins, and `cargo test -p hub`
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
    /// A CLI command bound to this home and Hub, immune to ambient CLI credential overrides.
    fn command(&self, args: &[&str]) -> Command {
        let mut command = Command::new(self.bin);
        command
            .args(args)
            .env("MYRLET_HOME", self.home)
            .env("MYRLET_HUB_URL", self.hub_url)
            .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .stdin(Stdio::null());
        command
    }

    /// Run a subcommand, asserting a clean exit, and parse its stdout JSON.
    pub(crate) fn run(&self, args: &[&str]) -> serde_json::Value {
        let output = self.command(args).output().expect("run myrlet cli");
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
        self.command(args).output().expect("run myrlet cli")
    }
}

/// Run a foreground `myrlet` command, asserting a clean exit.
pub(crate) fn run_cli_once(cli: &Path, home: &Path, args: &[&str]) {
    let output = Command::new(cli)
        .args(args)
        .env("MYRLET_HOME", home)
        .env_remove("MYRLET_CREDENTIAL_MODE")
        .env_remove("MYRLET_ADMIN_TOKEN")
        .stdout(Stdio::null())
        .output()
        .expect("run myrlet");
    assert!(
        output.status.success(),
        "myrlet {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Retry `probe` until it yields a value or `limit` elapses.
pub(crate) fn poll<T>(what: &str, limit: Duration, mut probe: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + limit;
    let mut pause = Duration::from_millis(25);
    while Instant::now() < deadline {
        if let Some(value) = probe() {
            return value;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        std::thread::sleep(pause.min(remaining));
        pause = (pause * 2).min(Duration::from_millis(200));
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
    start_hub_with_config(hub, home, "").await
}

/// Start a fresh Hub with optional scenario-specific YAML, retrying port collisions.
pub(crate) async fn start_hub_with_config(
    hub: &Path,
    home: &Path,
    extra: &str,
) -> (ChildGuard, u16) {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let port = free_port();
        match try_start_hub_on_port(hub, home, port, extra, deadline).await {
            Some(guard) => {
                // Scope the CLI credential to the port the Hub actually bound.
                write_admin_credentials_file(home, &hub_url(port));
                return (guard, port);
            }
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
    try_start_hub_on_port(
        hub,
        home,
        port,
        "",
        Instant::now() + Duration::from_secs(10),
    )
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
    extra: &str,
    deadline: Instant,
) -> Option<ChildGuard> {
    let url = format!("http://127.0.0.1:{port}");
    let env_home = home.to_str().expect("utf-8 home");
    // The bind address comes from `hub/hub.yaml` alone; environment variables never
    // override it.
    write_hub_yaml_with(home, port, extra);
    // Seed before the Hub opens the database so its single writer never races a second
    // connection. The seed is an ordinary revocable Admin credential.
    if !home.join("hub").join("hub.sqlite").exists() {
        seed_admin_credential(home);
    }
    let mut guard = spawn_daemon(hub, &[("MYRLET_HOME", env_home)]);
    let health = format!("{url}/v1/health");
    let client = reqwest::Client::new();
    let deadline = deadline.min(Instant::now() + Duration::from_secs(10));
    while Instant::now() < deadline {
        // A Hub that already exited (busy port, unreadable home) can never get healthy.
        if guard.0.try_wait().expect("check Hub exit").is_some() {
            return None;
        }
        if client
            .get(&health)
            .timeout(deadline.saturating_duration_since(Instant::now()))
            .send()
            .await
            .is_ok_and(|r| r.status().is_success())
            && guard.0.try_wait().expect("check Hub exit").is_none()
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
    write_admin_credentials_file(home, hub_url);
}

/// Seed one Admin CLI credential into a fresh Hub data root before the Hub starts.
///
/// The production bootstrap is `myrlet create credential --local` plus `myrlet login` over
/// `hub/admin.sock`; Local Root accepts only UID 0, and the cross-process suite runs as an
/// ordinary user. This precondition therefore inserts an ordinary revocable credential row
/// of exactly the kind an authenticated Admin issuance creates. The full Local Root and
/// issuance round trips are covered by the store, API, and CLI suites. The row is inserted
/// with plain SQL so this synchronous helper never has to drive the store's async facade.
fn seed_admin_credential(home: &Path) {
    use protocol::MyrletHome;
    let resolved = MyrletHome::resolve(Some(home)).expect("resolve home");
    store::HubStore::seed_admin_credential_on_disk(
        &resolved.hub_database(),
        "adm_e2e_seed",
        ADMIN_TOKEN,
    )
    .expect("seed admin credential");
}

/// Bootstrap one Admin CLI credential for an operator home over the Hub's local Root
/// socket: `create credential --local` issues it once and `login` stores it from stdin.
#[allow(dead_code)]
pub(crate) fn bootstrap_operator_credential(operator_home: &Path, hub_home: &Path, hub_url: &str) {
    let cli = binaries_myrlet();
    let issued = Command::new(&cli)
        .args(["--json", "create", "credential", "--local"])
        .env("MYRLET_HOME", hub_home)
        .env("MYRLET_HUB_URL", hub_url)
        .env_remove("MYRLET_CREDENTIAL_MODE")
        .env_remove("MYRLET_ADMIN_TOKEN")
        .stdin(Stdio::null())
        .output()
        .expect("create local credential");
    assert!(
        issued.status.success(),
        "Local Root credential issuance failed: {}",
        String::from_utf8_lossy(&issued.stderr)
    );
    let receipt: serde_json::Value =
        serde_json::from_slice(&issued.stdout).expect("credential json");
    let credential_id = receipt["adminCredential"]["credentialId"]
        .as_str()
        .expect("credential id");
    let credential = receipt["adminCredential"]["credential"]
        .as_str()
        .expect("credential");
    let output = run_with_secret(
        Command::new(&cli)
            .args(["login", "--credential-id", credential_id])
            .env("MYRLET_HOME", operator_home)
            .env("MYRLET_HUB_URL", hub_url)
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .env_remove("MYRLET_ADMIN_TOKEN"),
        credential,
    );
    assert!(
        output.status.success(),
        "auth login did not complete: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The `myrlet` CLI next to the test's `hub` binary.
#[allow(dead_code)]
fn binaries_myrlet() -> PathBuf {
    let hub = PathBuf::from(env!("CARGO_BIN_EXE_hub"));
    hub.parent()
        .expect("bin dir")
        .join(format!("myrlet{}", std::env::consts::EXE_SUFFIX))
}

/// Write the operator's stored Admin credential file (`0600`) for the seeded credential.
fn write_admin_credentials_file(home: &Path, hub_url: &str) {
    let record = serde_json::json!({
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
fn write_hub_yaml_with(home: &Path, port: u16, extra: &str) {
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

/// One observable event from the test proxy in front of the real Hub.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ProxyEvent {
    /// A Worker WSS session received `hub.welcome` with this connection ID.
    Welcome(String),
    /// The proxy forwarded the first `task.cancel` on the armed session and then dropped
    /// the Worker-side transport before its answer could reach the Hub.
    DroppedAfterCancel(String),
    /// The Hub closed the Hub-facing side of a session whose Worker transport was dropped.
    OldSessionClosed(String),
}

/// A loopback HTTP/WebSocket proxy in front of a real Hub.
///
/// Ordinary HTTP is piped through untouched. A WebSocket session is terminated on both
/// sides so the test can observe `hub.welcome`, and once armed, cut the Worker transport
/// immediately after forwarding the first `task.cancel` replay frame.
pub(crate) struct WorkerProxy {
    pub(crate) url: String,
    drop_after_first_cancel: Arc<AtomicBool>,
    events: mpsc::UnboundedReceiver<ProxyEvent>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for WorkerProxy {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl WorkerProxy {
    /// Bind a loopback proxy that forwards HTTP and WebSocket traffic to `hub_url`.
    pub(crate) async fn start(hub_url: &str) -> Self {
        let hub_addr = hub_url
            .strip_prefix("http://")
            .expect("plaintext loopback hub")
            .parse::<SocketAddr>()
            .expect("hub socket address");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind proxy");
        let address = listener.local_addr().expect("proxy address");
        let drop_after_first_cancel = Arc::new(AtomicBool::new(false));
        let (events_tx, events) = mpsc::unbounded_channel();
        let armed = Arc::clone(&drop_after_first_cancel);
        let task = tokio::spawn(async move {
            loop {
                let Ok((worker, _)) = listener.accept().await else {
                    break;
                };
                let events = events_tx.clone();
                let armed = Arc::clone(&armed);
                tokio::spawn(async move {
                    let _ = proxy_connection(worker, hub_addr, armed, events).await;
                });
            }
        });
        Self {
            url: format!("http://{address}"),
            drop_after_first_cancel,
            events,
            task,
        }
    }

    /// Arm the next WSS session that receives a `task.cancel` to drop its Worker transport
    /// after forwarding only that first cancellation frame.
    pub(crate) fn arm_drop_after_first_cancel(&self) {
        self.drop_after_first_cancel.store(true, Ordering::SeqCst);
    }

    /// Wait for the next proxy event.
    pub(crate) async fn next_event(&mut self) -> ProxyEvent {
        tokio::time::timeout(Duration::from_secs(15), self.events.recv())
            .await
            .expect("proxy event timed out")
            .expect("proxy event channel closed")
    }

    /// Take any already-queued proxy event.
    pub(crate) fn try_next_event(&mut self) -> Option<ProxyEvent> {
        self.events.try_recv().ok()
    }
}

async fn proxy_connection(
    mut worker: tokio::net::TcpStream,
    hub_addr: SocketAddr,
    armed: Arc<AtomicBool>,
    events: mpsc::UnboundedSender<ProxyEvent>,
) -> std::io::Result<()> {
    let mut head = vec![0u8; 16 * 1024];
    let length = loop {
        let length = worker.peek(&mut head).await?;
        if length == 0 {
            return Ok(());
        }
        if head[..length]
            .windows(4)
            .any(|window| window == b"\r\n\r\n")
            || length == head.len()
        {
            break length;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    };
    let request_head = String::from_utf8_lossy(&head[..length]);
    let is_websocket = request_head.lines().any(|line| {
        let Some((name, value)) = line.split_once(':') else {
            return false;
        };
        name.trim().eq_ignore_ascii_case("upgrade")
            && value.trim().eq_ignore_ascii_case("websocket")
    });
    if !is_websocket {
        let mut upstream = tokio::net::TcpStream::connect(hub_addr).await?;
        tokio::io::copy_bidirectional(&mut worker, &mut upstream).await?;
        return Ok(());
    }

    let authorization = request_head.lines().find_map(|line| {
        let (name, value) = line.split_once(':')?;
        name.trim()
            .eq_ignore_ascii_case("authorization")
            .then(|| value.trim().to_owned())
    });
    let worker_socket = tokio_tungstenite::accept_async(worker)
        .await
        .map_err(std::io::Error::other)?;
    let (mut worker_sink, mut worker_source) = worker_socket.split();

    let mut request = format!("ws://{hub_addr}/v1/worker/connect")
        .into_client_request()
        .map_err(std::io::Error::other)?;
    if let Some(authorization) = authorization {
        request.headers_mut().insert(
            "authorization",
            HeaderValue::from_str(&authorization).map_err(std::io::Error::other)?,
        );
    }
    let (hub_socket, _) = tokio_tungstenite::connect_async(request)
        .await
        .map_err(std::io::Error::other)?;
    let (mut hub_sink, mut hub_source) = hub_socket.split();

    let mut connection_id = String::new();
    loop {
        tokio::select! {
            message = hub_source.next() => {
                let Some(message) = message else { break };
                let message = message.map_err(std::io::Error::other)?;
                let drop_after_forward = if let WsMessage::Text(text) = &message {
                    match serde_json::from_str::<serde_json::Value>(text) {
                        Ok(value) if value["kind"] == "hub.welcome" => {
                            if let Some(id) = value["payload"]["connectionId"].as_str() {
                                connection_id = id.to_owned();
                                let _ = events.send(ProxyEvent::Welcome(connection_id.clone()));
                            }
                            false
                        }
                        Ok(value)
                            if value["kind"] == "task.cancel"
                                && armed.swap(false, Ordering::SeqCst) =>
                        {
                            true
                        }
                        _ => false,
                    }
                } else {
                    false
                };
                worker_sink
                    .send(message)
                    .await
                    .map_err(std::io::Error::other)?;
                if drop_after_forward {
                    let _ = events.send(ProxyEvent::DroppedAfterCancel(connection_id.clone()));
                    drop(worker_sink);
                    drop(worker_source);
                    // Keep the Hub-facing socket open until the replacement session
                    // supersedes it, then report that the old session finished.
                    tokio::spawn(async move {
                        let _keep_open = hub_sink;
                        while let Some(Ok(_)) = hub_source.next().await {}
                        let _ = events.send(ProxyEvent::OldSessionClosed(connection_id));
                    });
                    return Ok(());
                }
            }
            message = worker_source.next() => {
                let Some(message) = message else { break };
                let message = message.map_err(std::io::Error::other)?;
                hub_sink.send(message).await.map_err(std::io::Error::other)?;
            }
        }
    }
    Ok(())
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

fn run_with_secret(command: &mut Command, secret: &str) -> std::process::Output {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn CLI");
    let written = writeln!(child.stdin.take().expect("CLI stdin"), "{secret}");
    let output = child.wait_with_output().expect("wait for CLI");
    written.expect("write CLI input");
    output
}

/// Enroll a fresh Worker and pair the real binary with its one-shot code.
pub(crate) fn enroll_and_pair(cli: &Cli<'_>, _worker: &Path, home: &Path, hub_url: &str) {
    let enrolled = cli.run(&["--json", "enroll"]);
    let code = enrolled["enrollmentCode"].as_str().expect("code");
    let output = run_with_secret(
        Command::new(cli.bin)
            .args(["pair", "--hub-url", hub_url])
            .env("MYRLET_HOME", home)
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .env_remove("MYRLET_ADMIN_TOKEN"),
        code,
    );
    assert!(
        output.status.success(),
        "myrlet pair failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The single Worker summary reported by `myrlet list workers`.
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
