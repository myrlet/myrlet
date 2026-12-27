//! `myrlet restore --local --input <backup.tar.gz> --target <hub-dir>` local CLI rules.

use crate::support::*;

#[tokio::test]
async fn restore_without_local_is_a_usage_error() {
    let (code, out, err) = run(
        &[
            "restore",
            "--input",
            "/tmp/backup.tar.gz",
            "--target",
            "/var/lib/myrlet/hub",
        ],
        Some("http://127.0.0.1:1"),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("requires --local"), "{err}");
    assert!(out.is_empty(), "{out}");
}

#[cfg(unix)]
#[tokio::test]
async fn restore_local_requires_the_os_administrator() {
    // SAFETY: geteuid takes no arguments and only reads the current process credential.
    if unsafe { libc::geteuid() } == 0 {
        return;
    }
    let root = private_tempdir();
    let (code, out, err) = run_with_home(
        &[
            "--json",
            "restore",
            "--local",
            "--input",
            "/tmp/backup.tar.gz",
            "--target",
            "/tmp/restore-target",
        ],
        "http://127.0.0.1:1",
        None,
        root.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(
        err.contains("OS administrator") || err.contains("UID 0"),
        "{err}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn root_restore_resolves_relative_paths_and_prints_the_verified_json_receipt() {
    // SAFETY: geteuid only reads the current process credential.
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let hub = root.path().join("hub");
    let target = root.path().join("restored");
    protocol::ensure_private_dir(&hub).unwrap();
    protocol::ensure_private_dir(&target).unwrap();
    drop(store::HubStore::open(&hub.join("hub.sqlite")).unwrap());
    let input = root.path().join("backup.tar.gz");
    let backup = store::backup::create_backup(&hub, &input, protocol::now_ms()).unwrap();
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_myrlet"))
        .current_dir(root.path())
        .env_clear()
        .env("TMPDIR", root.path())
        .args([
            "--json",
            "restore",
            "--local",
            "--input",
            "backup.tar.gz",
            "--target",
            "restored",
        ])
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let receipt: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        receipt["input"],
        input.canonicalize().unwrap().to_string_lossy().as_ref()
    );
    assert_eq!(
        receipt["target"],
        target.canonicalize().unwrap().to_string_lossy().as_ref()
    );
    assert_eq!(receipt["files"], backup.files);
    assert!(target.join("hub.sqlite").is_file());
}
