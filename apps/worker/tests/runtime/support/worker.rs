//! Worker runtime boot/stop lifecycle and the `worker.yaml`/credential fixtures it needs.

use std::sync::Arc;
use std::time::Duration;

use tokio::sync::watch;

use execution::WorkerConfig;
use protocol::{ExecutorKind, MyrletHome, WorkerId};
use worker::runtime::WorkerRuntime;
use worker_sdk::credentials::{save_credentials, WorkerCredentials};

use crate::support::{temp_home, write_config, CREDENTIAL, WORKER_ID};

/// One Worker runtime started over a fresh home and the stub Hub.
pub struct Running {
    /// Kept alive so the home outlives the runtime.
    _directory: tempfile::TempDir,
    pub home: MyrletHome,
    shutdown: watch::Sender<bool>,
    worker: tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
}

impl Running {
    /// Signal shutdown and require a clean exit inside the product's drain bound.
    pub async fn stop(self) {
        stop_worker(self.worker, self.shutdown).await;
    }
}

/// Write the config, store credentials, and start one Worker runtime against `hub`.
pub fn boot(hub: &super::StubHub, yaml: &str) -> Running {
    assert!(!hub.url.is_empty(), "the stub Hub has a URL");
    let (directory, home) = temp_home();
    boot_in(directory, home, yaml, None)
}

/// Like [`boot`], with `adapter` installed for `kind` before the runtime starts.
pub fn boot_with_adapter(
    hub: &super::StubHub,
    yaml: &str,
    kind: ExecutorKind,
    adapter: Arc<dyn execution::ExecutorAdapter>,
) -> Running {
    assert!(!hub.url.is_empty(), "the stub Hub has a URL");
    let (directory, home) = temp_home();
    boot_in(directory, home, yaml, Some((kind, adapter)))
}

/// Start one Worker runtime over an existing home (for example one seeded with records).
pub fn boot_in(
    directory: tempfile::TempDir,
    home: MyrletHome,
    yaml: &str,
    adapter: Option<(ExecutorKind, Arc<dyn execution::ExecutorAdapter>)>,
) -> Running {
    write_config(&home, yaml);
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(&home.worker_credentials(), &credentials(), &config.hub).expect("credentials");
    let mut runtime = WorkerRuntime::new(home.clone(), config, credentials()).expect("runtime");
    if let Some((kind, adapter)) = adapter {
        runtime.install_adapter(kind, adapter);
    }
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });
    Running {
        _directory: directory,
        home,
        shutdown,
        worker,
    }
}

/// Start from an existing config without writing credentials or performing a handshake.
pub fn spawn_configured(
    home: &MyrletHome,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home.clone(), config, credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    (worker, shutdown)
}

/// Allow more than the Worker's default 30 s `shutdownTimeoutMs` drain bound so a test fails
/// on a drain that never returns rather than on ordinary process-group cleanup.
const SHUTDOWN_BOUND: Duration = Duration::from_secs(35);

/// Wait for the Worker runtime task to exit cleanly after `shutdown` is signalled.
///
/// Each failure mode is asserted separately so a shutdown regression cannot pass silently:
/// the runtime must exit within the product's drain bound, the task must join, and `run()`
/// must return `Ok`. Tests that own a live Harness therefore wait out the configured drain
/// instead of detaching the runtime.
pub async fn stop_worker(
    worker: tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    shutdown: tokio::sync::watch::Sender<bool>,
) {
    shutdown.send(true).expect("signal shutdown");
    let joined = tokio::time::timeout(SHUTDOWN_BOUND, worker)
        .await
        .expect("worker runtime exited within its shutdown bound")
        .expect("worker runtime task joined");
    joined.expect("worker runtime returned Ok");
}

/// Credential document matching [`crate::support::WORKER_ID`] and
/// [`crate::support::CREDENTIAL`].
pub fn credentials() -> WorkerCredentials {
    WorkerCredentials {
        worker_id: WorkerId::new(WORKER_ID).unwrap(),
        credential: CREDENTIAL.to_owned(),
    }
}

/// Flat `worker.yaml` with `slots` Slots and the given `process` Executors.
///
/// Stub executions do not need the 30 s production drain window: a short bound lets shutdown
/// cancel them promptly instead of waiting for a natural exit. Tests that exercise the drain
/// bound itself write their own `worker.yaml` with an explicit `shutdownTimeoutMs`.
pub fn process_yaml(hub_url: &str, slots: u16, executors: &[&str]) -> String {
    let mut yaml = format!("hub: {hub_url}\nshutdownTimeoutMs: 2000\nslots: {slots}\nexecutors:\n");
    for script in executors {
        let script = format!("'{}'", script.replace('\'', "''"));
        yaml.push_str(&format!(
            "  - kind: process\n    path: /bin/sh\n    args: [\"-c\", {script}]\n"
        ));
    }
    yaml
}

/// Flat `worker.yaml` with a single `claude` Executor whose `path` is `program`.
pub fn claude_yaml(hub_url: &str, slots: u16, program: &str) -> String {
    format!("hub: {hub_url}\nslots: {slots}\nexecutors:\n  - kind: claude\n    path: {program}\n")
}
