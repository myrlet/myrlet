//! Execution-local control-socket commands.

use crate::support::*;

#[tokio::test]
async fn execution_local_commands_require_a_worker_socket() {
    let url = "http://127.0.0.1:1";
    for args in [
        vec!["context", "show", "task_01"],
        vec!["context", "prompts", "read", "task_01"],
        vec!["context", "skills", "read", "task_01", "review"],
        vec!["progress", "sync", "task_01"],
        vec!["result", "check", "task_01"],
        vec!["result", "sync", "task_01"],
        vec!["result", "status", "task_01"],
    ] {
        let (code, _, err) = run(&args, Some(url), Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "result {args:?}");
        assert!(err.contains("MYRLET_HOME"), "result {args:?}: {err}");
    }
}

#[cfg(unix)]
#[tokio::test]
async fn context_show_reads_the_claim_snapshot_from_the_worker_socket() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let home = short_worker_home("worker-bearer");
    let socket = home.path().join("worker/control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut request)
            .unwrap();
        let request: Value = serde_json::from_str(request.trim()).unwrap();
        assert_eq!(request["operation"], "context_show");
        assert_eq!(request["taskId"], "task_01");
        stream
            .write_all(
                json!({
                    "operation": "context_show",
                    "taskId": "task_01",
                    "localReceipt": true,
                    "hubConfirmed": null,
                    "outcome": "claim-captured prompt context",
                    "warnings": [],
                    "context": {
                        "workspaceId": "ops",
                        "prompts": [{"name":"review","source":"worker:wkr_000000000000","byteLength":18}],
                        "skills": [{"name":"review","sources":["hub"],"description":"Review safely."}],
                        "truncated": false
                    }
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        stream.write_all(b"\n").unwrap();
    });

    let (code, stdout, stderr) = run_with_home(
        &["--json", "context", "show", "task_01"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
    let reply: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(reply["context"]["workspaceId"], "ops");
    assert_eq!(reply["context"]["prompts"][0]["name"], "review");
    assert_eq!(reply["context"]["prompts"][0]["byteLength"], 18);
    assert_eq!(reply["context"]["skills"][0]["sources"][0], "hub");
    server.join().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn context_reads_page_through_the_worker_socket_and_print_the_continuation() {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixListener;

    let home = short_worker_home("worker-bearer");
    let socket = home.path().join("worker/control.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = String::new();
        BufReader::new(stream.try_clone().unwrap())
            .read_line(&mut request)
            .unwrap();
        let request: Value = serde_json::from_str(request.trim()).unwrap();
        assert_eq!(request["operation"], "context_prompts_read");
        assert_eq!(request["taskId"], "task_01");
        assert_eq!(request["name"], "review");
        assert_eq!(request["cursor"], "10");
        stream
            .write_all(
                json!({
                    "operation": "context_prompts_read",
                    "taskId": "task_01",
                    "localReceipt": true,
                    "hubConfirmed": null,
                    "outcome": "partial context read; continue with --cursor",
                    "warnings": [],
                    "page": {
                        "taskId": "task_01",
                        "kind": "prompts",
                        "name": "review",
                        "text": "first page",
                        "done": false,
                        "nextCursor": "20"
                    }
                })
                .to_string()
                .as_bytes(),
            )
            .unwrap();
        stream.write_all(b"\n").unwrap();
    });

    let (code, stdout, stderr) = run_with_home(
        &[
            "context", "prompts", "read", "task_01", "review", "--cursor", "10",
        ],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
    assert!(stdout.contains("first page"), "{stdout}");
    assert!(
        stdout.contains("Continue: myrlet context prompts read task_01 review --cursor 20"),
        "{stdout}"
    );
    server.join().unwrap();
}

#[cfg(unix)]
#[tokio::test]
async fn skill_continuations_use_the_plural_command_and_preserve_the_exact_path() {
    for (path, quoted) in [
        ("SKILL.md", "SKILL.md"),
        ("references/checklist.md", "references/checklist.md"),
        ("references/check list.md", "'references/check list.md'"),
        (
            "references/check list's.md",
            "'references/check list'\\''s.md'",
        ),
    ] {
        let home = short_worker_home("worker-bearer");
        let (server, _socket) = serve_one_local_request(
            home.path(),
            json!({
                "operation": "context_skills_read",
                "taskId": "task_01",
                "localReceipt": true,
                "hubConfirmed": null,
                "outcome": "partial context read; continue with --cursor",
                "warnings": [],
                "page": {
                    "taskId": "task_01",
                    "kind": "skill",
                    "name": "review",
                    "path": path,
                    "text": "first skill page",
                    "done": false,
                    "nextCursor": "20"
                }
            }),
        );

        let (code, stdout, stderr) = run_with_home(
            &[
                "context", "skills", "read", "task_01", "review", path, "--cursor", "10",
            ],
            "http://127.0.0.1:1",
            None,
            home.path(),
        )
        .await;
        assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
        let request = server.join().unwrap();
        let request: Value = serde_json::from_str(&request).unwrap();
        assert_eq!(request["operation"], "context_skills_read");
        assert_eq!(request["path"], path);
        assert!(
            stdout.contains(&format!(
                "Continue: myrlet context skills read task_01 review {quoted} --cursor 20"
            )),
            "{stdout}"
        );
    }
}

#[tokio::test]
async fn progress_sync_uses_only_the_local_control_socket() {
    let home = short_worker_home("worker-bearer");
    let (server, _socket) = serve_one_local_request(
        home.path(),
        json!({
            "operation": "progress_sync",
            "taskId": "task_01",
            "localReceipt": true,
            "hubConfirmed": true,
            "outcome": "the Hub holds the current progress",
        }),
    );

    // A Hub URL that cannot answer proves the command never reaches the Hub.
    let (code, out, err) = run_with_home(
        &["--json", "progress", "sync", "task_01"],
        "http://127.0.0.1:1",
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request = server.join().unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["operation"], "progress_sync");
    assert_eq!(request["taskId"], "task_01");
    // The CLI supplies neither a path nor a report body.
    assert_eq!(request.as_object().map(serde_json::Map::len), Some(2));

    let reply: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(reply["operation"], "progress_sync");
    assert_eq!(reply["localReceipt"], true);
    assert_eq!(reply["hubConfirmed"], true);

    // The human rendering names the operation, the Task, and both observations.
    let home = short_worker_home("worker-bearer");
    let (server, _socket) = serve_one_local_request(
        home.path(),
        json!({
            "operation": "progress_sync",
            "taskId": "task_01",
            "localReceipt": true,
            "hubConfirmed": false,
            "outcome": "valid report; delivery pending",
        }),
    );
    let (code, out, err) = run_with_home(
        &["progress", "sync", "task_01"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    server.join().unwrap();
    assert!(out.contains("Operation: progress_sync"), "{out}");
    assert!(out.contains("HubConfirmed: false"), "{out}");
    assert!(
        out.contains("Outcome: valid report; delivery pending"),
        "{out}"
    );
}

#[tokio::test]
async fn progress_sync_rejects_an_unknown_shape_without_a_worker() {
    let url = "http://127.0.0.1:1";
    // A missing Task ID, an unknown operation, and extra arguments are usage errors.
    for args in [
        vec!["progress", "sync"],
        vec!["progress", "pull", "task_01"],
        vec!["progress", "sync", "task_01", "extra"],
    ] {
        let (code, _, err) = run(&args, Some(url), Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
    }
}
