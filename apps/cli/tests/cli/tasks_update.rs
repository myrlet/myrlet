//! Task routing edits and their validation.

use crate::support::*;

#[tokio::test]
async fn update_sets_each_routing_field_and_preserves_the_others() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let body = update_body(
        &hub,
        &url,
        &["--capability", "gpu", "--capability", "docker"],
    )
    .await;
    assert_eq!(
        body["routing"]["requiredCapabilities"],
        json!(["gpu", "docker"])
    );
    assert!(body.get("title").is_none(), "unrelated fields stay omitted");

    let body = update_body(&hub, &url, &["--preferred-worker-id", "00000000000B0000"]).await;
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000B0000");

    let body = update_body(&hub, &url, &["--preferred-executor-kind", "codex"]).await;
    assert_eq!(body["routing"]["preferredExecutorKind"], "codex");

    let body = update_body(&hub, &url, &["--preferred-executor-name", "dsh"]).await;
    assert_eq!(body["routing"]["preferredExecutorName"], "dsh");
}

#[tokio::test]
async fn update_clears_each_optional_routing_field() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let body = update_body(&hub, &url, &["--clear-preferred-worker"]).await;
    assert_eq!(body["routing"], json!({"preferredWorkerId":null}));

    let body = update_body(&hub, &url, &["--clear-preferred-executor-kind"]).await;
    assert_eq!(body["routing"], json!({"preferredExecutorKind":null}));

    let body = update_body(&hub, &url, &["--clear-preferred-executor-name"]).await;
    assert_eq!(body["routing"], json!({"preferredExecutorName":null}));

    let body = update_body(&hub, &url, &["--clear-capabilities"]).await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!([]));
}

#[tokio::test]
async fn update_routing_preserves_content_edits_and_the_file_source() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let body = update_body(
        &hub,
        &url,
        &[
            "--title",
            "Renamed",
            "--preferred-worker-id",
            "00000000000B0000",
        ],
    )
    .await;
    assert_eq!(body["title"], "Renamed");
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000B0000");

    let file = temp_json(
        "update-routing",
        r#"{"routing":{"requiredCapabilities":["shell"],"preferredExecutorKind":"codex"}}"#,
    );
    let body = update_body(
        &hub,
        &url,
        &[
            "--file",
            file.path().to_str().unwrap(),
            "--preferred-worker-id",
            "00000000000D0000",
        ],
    )
    .await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["shell"]));
    assert_eq!(body["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000D0000");

    let _ = ok(&["update", "R1DX502S605EFK24", "--title", "Only"], &url).await;
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "PATCH");
    assert!(request.body.get("routing").is_none(), "{}", request.body);
}

#[tokio::test]
async fn update_rejects_invalid_routing_flags_and_conflicts() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    for (args, needle) in [
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--preferred-executor-kind",
                "bogus",
            ],
            "--preferred-executor-kind",
        ),
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--preferred-executor-name",
                "Not An Alias",
            ],
            "--preferred-executor-name",
        ),
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--preferred-worker-id",
                "not-a-worker",
            ],
            "--preferred-worker-id",
        ),
        (
            vec!["update", "R1DX502S605EFK24", "--capability", "Bad_Name"],
            "--capability",
        ),
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--capability",
                "gpu",
                "--clear-capabilities",
            ],
            "cannot be used with",
        ),
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--preferred-worker-id",
                "00000000000A0000",
                "--clear-preferred-worker",
            ],
            "cannot be used with",
        ),
        (vec!["update", "R1DX502S605EFK24"], "at least one"),
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains(needle), "{args:?}: {err}");
    }
    assert!(
        hub.all().is_empty(),
        "invalid routing flags never reach the Hub"
    );
}

/// Run one `update <task-id>` against the stub and return the recorded request body.
async fn update_body(hub: &Hub, url: &str, args: &[&str]) -> Value {
    let mut full = vec!["update", "R1DX502S605EFK24"];
    full.extend_from_slice(args);
    let before = hub.all().len();
    let _ = ok(&full, url).await;
    assert_eq!(hub.all().len(), before + 1, "no client read-modify-write");
    assert_eq!(hub.all().last().unwrap().method, "PATCH");
    hub.all().pop().unwrap().body
}

#[tokio::test]
async fn update_sets_replaces_and_clears_the_task_handle() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let body = update_body(&hub, &url, &["--handle", "review-42"]).await;
    assert_eq!(body["handle"], "review-42");
    assert!(body.get("title").is_none(), "{}", body);

    let body = update_body(&hub, &url, &["--clear-handle"]).await;
    assert_eq!(body["handle"], Value::Null);

    // A flag overrides or clears a handle supplied through --file.
    let file = temp_json("update-handle", r#"{"handle":"from-file"}"#);
    let body = update_body(&hub, &url, &["--file", file.path().to_str().unwrap()]).await;
    assert_eq!(body["handle"], "from-file");
    let body = update_body(
        &hub,
        &url,
        &[
            "--file",
            file.path().to_str().unwrap(),
            "--handle",
            "from-flag",
        ],
    )
    .await;
    assert_eq!(body["handle"], "from-flag");
    let body = update_body(
        &hub,
        &url,
        &["--file", file.path().to_str().unwrap(), "--clear-handle"],
    )
    .await;
    assert_eq!(body["handle"], Value::Null);
}

#[tokio::test]
async fn update_rejects_invalid_handles_and_handle_conflicts_without_requests() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    for (args, needle) in [
        (
            vec!["update", "R1DX502S605EFK24", "--handle", "owner"],
            "reserved",
        ),
        (
            vec!["update", "R1DX502S605EFK24", "--handle", "Not-A-Handle"],
            "handle",
        ),
        (
            vec!["update", "R1DX502S605EFK24", "--handle", "trailing-"],
            "handle",
        ),
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--handle",
                "review-42",
                "--clear-handle",
            ],
            "cannot be used with",
        ),
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains(needle), "{args:?}: {err}");
    }
    assert!(
        hub.all().is_empty(),
        "invalid handle flags never reach the Hub"
    );
}

#[tokio::test]
async fn removed_task_schedule_flags_are_usage_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for args in [
        vec!["update", "R1DX502S605EFK24", "--trigger-at-ms", "8000"],
        vec!["update", "R1DX502S605EFK24", "--repeat", "true"],
        vec!["update", "R1DX502S605EFK24", "--clear-trigger"],
        vec!["create", "task", "--title", "T", "--repeat"],
        vec!["update", "R1DX502S605EFK24", "--preferred-role", "gpu"],
        vec!["update", "R1DX502S605EFK24", "--clear-preferred-role"],
        vec![
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--preferred-role",
            "gpu",
        ],
    ] {
        let (code, _, _) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}");
    }
    assert!(hub.all().is_empty());
}

#[tokio::test]
async fn message_and_task_flags_never_cross_operation_boundaries() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let message = "message:msg_0123456789abcdef0123456789abcdef";
    let task = "VDEF9MW1430B91M0";
    for args in [
        vec!["append", message, "--message", "more"],
        vec![
            "append",
            message,
            "--message",
            "more",
            "--request-id",
            "req",
        ],
        vec![
            "append",
            task,
            "--message",
            "more",
            "--idempotency-key",
            "key",
        ],
        vec!["create", "message", "--title", "oops", "--message", "hi"],
        vec![
            "create",
            "task",
            "--title",
            "T",
            "--repeat-every-seconds",
            "60",
        ],
        vec!["update", message, "--read", "--message", "hi"],
        vec!["update", message, "--read", "--unread"],
        vec!["update", task, "--read"],
        vec!["append", message, "--message", "more", "--wait"],
        vec!["update", task, "--trigger-at-ms", "42", "--clear-trigger"],
        vec!["show", "message:../tasks"],
        vec!["list", "messages", "--limit", "51"],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2), "{args:?}: {err}");
    }
    assert!(hub.all().is_empty());
}
