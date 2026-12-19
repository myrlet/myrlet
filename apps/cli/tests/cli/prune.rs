//! `myrlet prune --local --older-than <duration> [--dry-run]` wire shape and receipts.

use crate::support::*;

#[cfg(unix)]
#[tokio::test]
async fn prune_local_sends_the_duration_and_prints_the_json_receipt() {
    let home = private_tempdir();
    let reply = json!({
        "operation": "prune",
        "ok": true,
        "message": "pruned",
        "prune": {
            "dryRun": false,
            "files": 3,
            "idempotencyKeys": 2,
            "bytesFreed": 4096,
        },
    });
    let server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) = run_with_home(
        &["--json", "prune", "--local", "--older-than", "30d"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(request["operation"], "prune");
    assert_eq!(request["olderThanMs"], 30 * 24 * 60 * 60 * 1_000_i64);
    assert_eq!(request["dryRun"], false);
    let receipt: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(receipt["operation"], "prune");
    assert_eq!(receipt["prune"]["dryRun"], false);
    assert_eq!(receipt["prune"]["files"], 3);
    assert_eq!(receipt["prune"]["idempotencyKeys"], 2);
    assert_eq!(receipt["prune"]["bytesFreed"], 4096);
}

#[cfg(unix)]
#[tokio::test]
async fn prune_local_dry_run_sets_the_flag_and_prints_the_receipt() {
    let home = private_tempdir();
    let reply = json!({
        "operation": "prune",
        "ok": true,
        "message": "dry run",
        "prune": {
            "dryRun": true,
            "files": 3,
            "idempotencyKeys": 2,
            "bytesFreed": 4096,
        },
    });
    let server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) = run_with_home(
        &["prune", "--local", "--older-than", "12h", "--dry-run"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(request["olderThanMs"], 12 * 60 * 60 * 1_000_i64);
    assert_eq!(request["dryRun"], true);
    assert!(out.contains("Prune dry run"), "{out}");
    assert!(out.contains("Archive files:     3"), "{out}");
    assert!(out.contains("Idempotency keys:  2"), "{out}");
    assert!(out.contains("Bytes freed:       4096"), "{out}");
}

#[cfg(unix)]
#[tokio::test]
async fn prune_local_text_output_prints_the_receipt_lines() {
    let home = private_tempdir();
    let reply = json!({
        "operation": "prune",
        "ok": true,
        "message": "pruned",
        "prune": {
            "dryRun": false,
            "files": 5,
            "idempotencyKeys": 7,
            "bytesFreed": 8192,
        },
    });
    let _server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) = run_with_home(
        &["prune", "--local", "--older-than", "7d"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("Prune complete"), "{out}");
    assert!(out.contains("Archive files:     5"), "{out}");
    assert!(out.contains("Idempotency keys:  7"), "{out}");
    assert!(out.contains("Bytes freed:       8192"), "{out}");
}

#[tokio::test]
async fn prune_without_local_is_a_usage_error() {
    let (code, out, err) = run(
        &["prune", "--older-than", "30d"],
        Some("http://127.0.0.1:1"),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("requires --local"), "{err}");
    assert!(out.is_empty(), "{out}");
}

#[tokio::test]
async fn prune_rejects_invalid_durations_before_contacting_the_hub() {
    for duration in ["0h", "30", "30x", "-1d", "1.5h"] {
        let (code, out, err) = run(
            &["prune", "--local", "--older-than", duration],
            Some("http://127.0.0.1:1"),
            Some("admin-token"),
        )
        .await;
        assert_eq!(code, ExitCode::from(2u8), "{duration}: {err}");
        assert!(err.contains("--older-than"), "{duration}: {err}");
        assert!(out.is_empty(), "{duration}: {out}");
    }
}

#[tokio::test]
async fn prune_requires_older_than() {
    let (code, out, err) = run(
        &["prune", "--local"],
        Some("http://127.0.0.1:1"),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--older-than"), "{err}");
    assert!(out.is_empty(), "{out}");
}
