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
