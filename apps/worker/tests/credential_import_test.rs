//! `credential-import` replaces the credential document only while holding the Worker
//! single-instance lock, so it can never swap the credential under a running daemon.

#![cfg(unix)]

use std::path::Path;
use std::process::{Command, Output};

use myrlet_protocol::paths::{write_private_file_atomic, MyrletHome};
use myrlet_protocol::{InstanceLock, WorkerCredentials, WorkerId};
use myrlet_worker_daemon::credentials::{load_credentials, save_credentials};

const SENTINEL: &str = "sentinel-bearer-secret";
const IMPORTED: &str = "imported-bearer-secret";

fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    (directory, home)
}

fn credentials(worker_id: &str, credential: &str) -> WorkerCredentials {
    WorkerCredentials {
        hub_id: "hub_test".into(),
        worker_id: WorkerId::new(worker_id),
        credential: credential.into(),
    }
}

fn write_import_file(home: &MyrletHome, credentials: &WorkerCredentials) -> std::path::PathBuf {
    let path = home.worker_dir().join("import-credentials.json");
    write_private_file_atomic(&path, &serde_json::to_vec(credentials).expect("serialize"))
        .expect("write import file");
    path
}

fn run_import(home: &Path, import_file: &Path) -> Output {
    Command::new(env!("CARGO_BIN_EXE_worker"))
        .args(["credential-import", "--file"])
        .arg(import_file)
        .env("MYRLET_HOME", home)
        .output()
        .expect("run worker credential-import")
}

#[test]
fn import_preserves_credentials_until_the_worker_lock_is_released() {
    let (directory, home) = temp_home();
    let stored = credentials("wkr_000000000000", SENTINEL);
    save_credentials(&home.worker_credentials(), &stored).expect("seed credentials");
    let before = std::fs::read(home.worker_credentials()).expect("read before");

    let imported = credentials("wkr_000000000001", IMPORTED);
    let import_file = write_import_file(&home, &imported);
    let lock = InstanceLock::acquire(&home.worker_lock()).expect("hold worker lock");

    let output = run_import(directory.path(), &import_file);
    assert!(!output.status.success(), "import must fail closed");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("already held"), "{stderr}");
    assert!(!stderr.contains(IMPORTED), "{stderr}");

    assert_eq!(
        std::fs::read(home.worker_credentials()).expect("read after"),
        before,
        "a blocked import must not change the credential file"
    );
    assert_eq!(
        load_credentials(&home.worker_credentials()).expect("stored credentials"),
        stored
    );
    drop(lock);
    let output = run_import(directory.path(), &import_file);
    assert!(
        output.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains(imported.worker_id.as_str()), "{stdout}");
    assert!(!stdout.contains(IMPORTED), "{stdout}");
    assert_eq!(
        load_credentials(&home.worker_credentials()).expect("stored credentials"),
        imported
    );
}
