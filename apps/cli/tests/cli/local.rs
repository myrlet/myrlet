//! Execution-local control-socket commands.

use protocol::{ClaimContextSnapshot, SpaceId, TaskContext, TaskDefinition, TaskId, WorkerId};

use crate::support::*;

#[tokio::test]
async fn execution_local_commands_require_a_worker_socket() {
    let url = "http://127.0.0.1:1";
    for args in [
        vec!["context", "R1DX502S605EFK24"],
        vec!["progress", "R1DX502S605EFK24"],
        vec!["result", "R1DX502S605EFK24"],
        vec!["result", "R1DX502S605EFK24", "--check"],
        vec!["result", "R1DX502S605EFK24", "--status"],
        vec!["attach", "R1DX502S605EFK24", "report.pdf"],
        vec!["detach", "R1DX502S605EFK24", "art_1"],
        vec!["link", "R1DX502S605EFK24", "https://example.test"],
        vec!["unlink", "R1DX502S605EFK24", "link_1"],
        vec!["done", "R1DX502S605EFK24"],
        vec!["done", "R1DX502S605EFK24", "--close"],
    ] {
        let (code, _, err) = run(&args, Some(url), Some("admin-token")).await;
        assert_eq!(code, ExitCode::from(2u8), "result {args:?}");
        assert!(err.contains("MYRLET_HOME"), "result {args:?}: {err}");
    }
}

fn context_reply() -> TaskContext {
    let definition: TaskDefinition =
        serde_json::from_value(json!({ "title": "Review", "prompt": "TASK-PROMPT" })).unwrap();
    let snapshot = ClaimContextSnapshot {
        space_id: SpaceId::new("general"),
        worker_id: WorkerId::new("0000000000000000").unwrap(),
        hub_prompt: Some("HUB-PROMPT".into()),
        space_prompt: None,
        worker_prompt: Some("WORKER-PROMPT".into()),
    };
    TaskContext::new(
        TaskId::new("R1DX502S605EFK24").unwrap(),
        &snapshot,
        definition,
        protocol::TaskRuntimeFacts::new("/tmp/R1DX502S605EFK24".into(), Some(1)),
    )
}

#[cfg(unix)]
#[tokio::test]
async fn context_prints_the_complete_markdown() {
    let home = short_worker_home("worker-bearer", "http://localhost");
    let context = context_reply();
    let (server, _socket) = serve_one_local_request(
        home.path(),
        json!({
            "operation": "context",
            "taskId": "R1DX502S605EFK24",
            "localReceipt": true,
            "hubConfirmed": null,
            "outcome": "the complete claim-captured context",
            "warnings": [],
            "context": context,
        }),
    );

    let (code, stdout, stderr) = run_with_home(
        &["context", "R1DX502S605EFK24"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
    let request = server.join().unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["operation"], "context");
    assert_eq!(request["taskId"], "R1DX502S605EFK24");
    assert_eq!(request.as_object().map(serde_json::Map::len), Some(2));

    assert_eq!(stdout, context.to_markdown());
    assert!(stdout.contains("# Hub"), "{stdout}");
    assert!(stdout.contains("HUB-PROMPT"), "{stdout}");
    assert!(
        stdout.contains("_No Space Prompt is set for space:general._"),
        "{stdout}"
    );
    assert!(stdout.contains("WORKER-PROMPT"), "{stdout}");
    assert!(stdout.contains("# Task"), "{stdout}");
    assert!(stdout.contains("TASK-PROMPT"), "{stdout}");
}

#[cfg(unix)]
#[tokio::test]
async fn context_json_prints_the_full_local_reply() {
    let home = short_worker_home("worker-bearer", "http://localhost");
    let context = context_reply();
    let (server, _socket) = serve_one_local_request(
        home.path(),
        json!({
            "operation": "context",
            "taskId": "R1DX502S605EFK24",
            "localReceipt": true,
            "hubConfirmed": null,
            "outcome": "complete",
            "warnings": [],
            "context": context,
        }),
    );

    let (code, stdout, stderr) = run_with_home(
        &["--json", "context", "R1DX502S605EFK24"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
    server.join().unwrap();
    let reply: Value = serde_json::from_str(&stdout).unwrap();
    assert_eq!(reply["operation"], "context");
    assert_eq!(reply["context"]["hub"]["prompt"], "HUB-PROMPT");
    assert_eq!(reply["context"]["task"]["definition"]["title"], "Review");
}

#[cfg(unix)]
#[tokio::test]
async fn an_incomplete_context_is_a_runtime_error_with_no_stdout() {
    for reply in [
        json!({
            "operation": "context",
            "taskId": "R1DX502S605EFK24",
            "localReceipt": false,
            "hubConfirmed": null,
            "outcome": "no locally recorded Task has this ID on this Worker",
            "warnings": [],
        }),
        json!({
            "operation": "context",
            "taskId": "R1DX502S605EFK24",
            "localReceipt": true,
            "hubConfirmed": null,
            "outcome": "the context could not be built",
            "warnings": [],
        }),
    ] {
        let home = short_worker_home("worker-bearer", "http://localhost");
        let (server, _socket) = serve_one_local_request(home.path(), reply.clone());
        let (code, stdout, stderr) = run_with_home(
            &["context", "R1DX502S605EFK24"],
            "http://127.0.0.1:1",
            None,
            home.path(),
        )
        .await;
        assert_eq!(code, ExitCode::from(1u8), "{stderr}");
        assert!(stdout.is_empty(), "{stdout}");
        assert!(
            stderr.contains(reply["outcome"].as_str().unwrap()),
            "{stderr}"
        );
        server.join().unwrap();
    }
}

#[tokio::test]
async fn progress_uses_only_the_local_control_socket() {
    let home = short_worker_home("worker-bearer", "http://localhost");
    let (server, _socket) = serve_one_local_request(
        home.path(),
        json!({
            "operation": "progress",
            "taskId": "R1DX502S605EFK24",
            "localReceipt": true,
            "hubConfirmed": true,
            "outcome": "the Hub holds the current progress",
        }),
    );

    // A Hub URL that cannot answer proves the command never reaches the Hub.
    let (code, out, err) = run_with_home(
        &["--json", "progress", "R1DX502S605EFK24"],
        "http://127.0.0.1:1",
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request = server.join().unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["operation"], "progress");
    assert_eq!(request["taskId"], "R1DX502S605EFK24");
    assert_eq!(request.as_object().map(serde_json::Map::len), Some(2));

    let reply: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(reply["operation"], "progress");
    assert_eq!(reply["localReceipt"], true);
    assert_eq!(reply["hubConfirmed"], true);
}

#[tokio::test]
async fn done_close_passes_the_flag_and_renders_the_close_receipt() {
    let home = short_worker_home("worker-bearer", "http://localhost");
    let (server, _socket) = serve_one_local_request(
        home.path(),
        json!({
            "operation": "done",
            "taskId": "R1DX502S605EFK24",
            "localReceipt": true,
            "hubConfirmed": true,
            "closeAccepted": true,
            "outcome": "the Hub holds the current result; close accepted",
        }),
    );
    let (code, out, err) = run_with_home(
        &["done", "R1DX502S605EFK24", "--close"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(request["operation"], "done");
    assert_eq!(request["taskId"], "R1DX502S605EFK24");
    assert_eq!(request["close"], true);
    assert!(out.contains("CloseAccepted: true"), "{out}");
    assert!(
        out.contains("Outcome: the Hub holds the current result; close accepted"),
        "{out}"
    );
}

#[tokio::test]
async fn result_modes_send_the_documented_operations() {
    for (flag, operation) in [
        (None, "result_sync"),
        (Some("--check"), "result_check"),
        (Some("--status"), "result_status"),
    ] {
        let home = short_worker_home("worker-bearer", "http://localhost");
        let (server, _socket) = serve_one_local_request(
            home.path(),
            json!({
                "operation": operation,
                "taskId": "R1DX502S605EFK24",
                "localReceipt": true,
                "hubConfirmed": null,
                "outcome": "done",
            }),
        );
        let mut args = vec!["result", "R1DX502S605EFK24"];
        if let Some(flag) = flag {
            args.push(flag);
        }
        let (code, _, err) = run_with_home(&args, "http://127.0.0.1:1", None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {err}");
        let request = server.join().unwrap();
        let request: Value = serde_json::from_str(&request).unwrap();
        assert_eq!(request["operation"], operation, "{args:?}");
    }
}

#[tokio::test]
async fn attach_resolves_a_relative_path_against_the_current_directory() {
    let home = short_worker_home("worker-bearer", "http://localhost");
    let (server, _socket) = serve_one_local_request(
        home.path(),
        json!({
            "operation": "attach",
            "taskId": "R1DX502S605EFK24",
            "localReceipt": true,
            "hubConfirmed": true,
            "deliverableOutcome": "confirmed",
            "outcome": "registered",
            "artifactId": "art_1",
        }),
    );
    let (code, _, err) = run_with_home(
        &["attach", "R1DX502S605EFK24", "report.pdf"],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request = server.join().unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    let path = request["path"].as_str().unwrap();
    assert!(path.starts_with('/'), "the path is absolute: {path}");
    assert!(path.ends_with("/report.pdf"), "{path}");
}

#[tokio::test]
async fn link_carries_an_optional_title() {
    let home = short_worker_home("worker-bearer", "http://localhost");
    let (server, _socket) = serve_one_local_request(
        home.path(),
        json!({
            "operation": "link",
            "taskId": "R1DX502S605EFK24",
            "localReceipt": true,
            "hubConfirmed": true,
            "deliverableOutcome": "confirmed",
            "outcome": "registered",
            "linkId": "lnk_1",
        }),
    );
    let (code, _, err) = run_with_home(
        &[
            "link",
            "R1DX502S605EFK24",
            "https://example.test/spec",
            "--title",
            "Spec",
        ],
        "http://127.0.0.1:1",
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request = server.join().unwrap();
    let request: Value = serde_json::from_str(&request).unwrap();
    assert_eq!(request["url"], "https://example.test/spec");
    assert_eq!(request["title"], "Spec");
}
