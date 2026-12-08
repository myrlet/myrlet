//! Shared fixtures for the one Worker integration-test binary: a stub Hub, a disposable
//! home, process probes, and the runtime boot/stop lifecycle. A helper a given topic module
//! does not touch is still part of the shared fixture surface rather than dead code.
//!
//! The surface is re-exported flat, so topic modules keep using `support::<helper>` no
//! matter which stub-Hub, Worker, process, or claim fixture owns it.

use std::time::Duration;

use myrlet_protocol::{ensure_private_dir, write_private_file_atomic, MyrletHome};

pub mod interactive;

mod claims;
mod hub;
mod process;
mod worker;

pub use claims::*;
pub use hub::*;
pub use process::*;
pub use worker::*;

pub const WORKER_ID: &str = "wkr_000000000000";
pub const CREDENTIAL: &str = "test-worker-credential";
pub const CONNECTION_ID: &str = "conn_stub";

/// Serialize tests that raise the process-wide `SIGUSR1` drain signal with tests that must
/// not observe it. `SIGUSR1` reaches every Worker in this test binary, so a drain test must
/// not run beside a test that expects to claim after a Task finishes.
pub static DRAIN_SIGNAL_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// The Hub's shared request-body bound echoed by the stub, so an oversized Activity upload
/// is rejected with `413` exactly as the real Hub would reject it.
pub const MAX_BODY_BYTES: usize = myrlet_protocol::MAX_REQUEST_BODY_BYTES;

/// A temporary `MYRLET_HOME` with its private `worker/` directory already created.
pub fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

/// Write `yaml` as the private `worker.yaml` under `home`.
pub fn write_config(home: &MyrletHome, yaml: &str) {
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");
}

/// Poll `probe` until it is true or `limit` elapses; returns the final value.
pub async fn eventually(mut probe: impl FnMut() -> bool, limit: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        if probe() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    probe()
}
