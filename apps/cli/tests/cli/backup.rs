//! `myrlet backup --local --output <path.tar.gz>` wire shape and receipt.

use crate::support::*;

#[cfg(unix)]
#[tokio::test]
async fn backup_local_sends_the_absolute_output_and_prints_the_receipt() {
    let home = private_tempdir();
    let output = home.path().join("hub-backup.tar.gz");
    let reply = json!({
        "operation": "backup",
        "ok": true,
        "message": "backup written",
        "backup": {
            "output": output.to_string_lossy(),
            "files": 4,
            "bytes": 2048,
            "sha256": "abc123",
        },
    });
    let server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) = run_with_home(
        &[
            "--json",
            "backup",
            "--local",
            "--output",
            output.to_str().unwrap(),
        ],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(request["operation"], "backup");
    assert_eq!(
        request["output"],
        output.to_string_lossy().as_ref(),
        "the Hub receives the absolute destination path"
    );
    let receipt: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(receipt["operation"], "backup");
    assert_eq!(receipt["backup"]["files"], 4);
    assert_eq!(receipt["backup"]["bytes"], 2048);
    assert_eq!(receipt["backup"]["sha256"], "abc123");
}

#[cfg(unix)]
#[tokio::test]
async fn backup_local_resolves_a_relative_output_against_the_cli_cwd() {
    let home = private_tempdir();
    let reply = json!({
        "operation": "backup",
        "ok": true,
        "message": "backup written",
        "backup": { "output": "/tmp/out.tar.gz", "files": 1, "bytes": 1, "sha256": "0" },
    });
    let server = serve_one_local_admin_request(home.path(), reply);
    let (code, _, err) = run_with_home(
        &["backup", "--local", "--output", "relative-backup.tar.gz"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    let expected = std::env::current_dir()
        .unwrap()
        .join("relative-backup.tar.gz");
    assert_eq!(request["output"], expected.to_string_lossy().as_ref());
}

#[cfg(unix)]
#[tokio::test]
async fn backup_local_text_output_prints_the_receipt_lines() {
    let home = private_tempdir();
    let reply = json!({
        "operation": "backup",
        "ok": true,
        "message": "backup written",
        "backup": { "output": "/tmp/backup.tar.gz", "files": 3, "bytes": 99, "sha256": "feed" },
    });
    let _server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) = run_with_home(
        &["backup", "--local", "--output", "/tmp/backup.tar.gz"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("Backup archive: /tmp/backup.tar.gz"), "{out}");
    assert!(out.contains("Files:       3"), "{out}");
    assert!(out.contains("SHA-256:     feed"), "{out}");
}

#[tokio::test]
async fn backup_without_local_is_a_usage_error() {
    let (code, out, err) = run(
        &["backup", "--output", "/tmp/backup.tar.gz"],
        Some("http://127.0.0.1:1"),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("requires --local"), "{err}");
    assert!(out.is_empty(), "{out}");
}
