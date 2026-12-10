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
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000A0000");
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");
    assert!(body.get("title").is_none(), "unrelated fields stay omitted");

    let body = update_body(&hub, &url, &["--preferred-worker-id", "00000000000B0000"]).await;
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000B0000");
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["docker"]));
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");

    let body = update_body(&hub, &url, &["--preferred-role", "gpu"]).await;
    assert_eq!(body["routing"]["preferredRole"], "gpu");
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000A0000");

    let body = update_body(&hub, &url, &["--preferred-executor-kind", "codex"]).await;
    assert_eq!(body["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(body["routing"]["preferredRole"], "builder");
}

#[tokio::test]
async fn update_clears_each_optional_routing_field() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let body = update_body(&hub, &url, &["--clear-preferred-worker"]).await;
    assert!(body["routing"]["preferredWorkerId"].is_null());
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["docker"]));

    let body = update_body(&hub, &url, &["--clear-preferred-role"]).await;
    assert!(body["routing"]["preferredRole"].is_null());
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000A0000");

    let body = update_body(&hub, &url, &["--clear-preferred-executor-kind"]).await;
    assert!(body["routing"]["preferredExecutorKind"].is_null());
    assert_eq!(body["routing"]["preferredRole"], "builder");

    let body = update_body(&hub, &url, &["--clear-capabilities"]).await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!([]));
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000A0000");
}

#[tokio::test]
async fn update_routing_preserves_content_edits_and_the_file_source() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let body = update_body(
        &hub,
        &url,
        &["--title", "Renamed", "--preferred-role", "gpu"],
    )
    .await;
    assert_eq!(body["title"], "Renamed");
    assert_eq!(body["routing"]["preferredRole"], "gpu");
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000A0000");

    let file = temp_json(
        "update-routing",
        r#"{"routing":{"requiredCapabilities":["shell"],"preferredRole":"from-file"}}"#,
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
    assert_eq!(body["routing"]["preferredRole"], "from-file");
    assert_eq!(body["routing"]["preferredWorkerId"], "00000000000D0000");

    let _ = ok(&["update", "R1DX502S605EFK24", "--title", "Only"], &url).await;
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "POST");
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
            vec!["update", "R1DX502S605EFK24", "--preferred-role", ""],
            "--preferred-role",
        ),
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--preferred-role",
                "gpu",
                "--clear-preferred-role",
            ],
            "cannot be combined",
        ),
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--capability",
                "gpu",
                "--clear-capabilities",
            ],
            "cannot be combined",
        ),
        (
            vec![
                "update",
                "R1DX502S605EFK24",
                "--preferred-worker-id",
                "00000000000A0000",
                "--clear-preferred-worker",
            ],
            "cannot be combined",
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
    let _ = ok(&full, url).await;
    hub.all().pop().unwrap().body
}
