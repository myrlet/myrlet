//! Task routing edits and their validation.

use crate::support::*;

#[tokio::test]
async fn update_sets_each_routing_field_and_preserves_the_others() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // Replacing requiredCapabilities keeps every other stored routing field.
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
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");
    assert!(body.get("title").is_none(), "unrelated fields stay omitted");

    // Each soft preference can be set on its own without touching the rest.
    let body = update_body(&hub, &url, &["--preferred-worker-id", "wkr_00000000000B"]).await;
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000B");
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["docker"]));
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");

    let body = update_body(&hub, &url, &["--preferred-role", "gpu"]).await;
    assert_eq!(body["routing"]["preferredRole"], "gpu");
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");

    let body = update_body(&hub, &url, &["--preferred-executor-kind", "codex"]).await;
    assert_eq!(body["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(body["routing"]["preferredRole"], "builder");

    // Several routing fields in one update land together.
    let body = update_body(
        &hub,
        &url,
        &[
            "--capability",
            "gpu",
            "--preferred-worker-id",
            "wkr_00000000000C",
            "--preferred-role",
            "reviewer",
            "--preferred-executor-kind",
            "pi",
        ],
    )
    .await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["gpu"]));
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000C");
    assert_eq!(body["routing"]["preferredRole"], "reviewer");
    assert_eq!(body["routing"]["preferredExecutorKind"], "pi");
}

#[tokio::test]
async fn update_clears_each_optional_routing_field() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // An explicit clear sends `null` for only that preference.
    let body = update_body(&hub, &url, &["--clear-preferred-worker"]).await;
    assert!(body["routing"]["preferredWorkerId"].is_null());
    assert_eq!(body["routing"]["preferredRole"], "builder");
    assert_eq!(body["routing"]["preferredExecutorKind"], "claude");
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["docker"]));

    let body = update_body(&hub, &url, &["--clear-preferred-role"]).await;
    assert!(body["routing"]["preferredRole"].is_null());
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");

    let body = update_body(&hub, &url, &["--clear-preferred-executor-kind"]).await;
    assert!(body["routing"]["preferredExecutorKind"].is_null());
    assert_eq!(body["routing"]["preferredRole"], "builder");

    // Clearing requiredCapabilities sends an empty list, not `null`.
    let body = update_body(&hub, &url, &["--clear-capabilities"]).await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!([]));
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");
}

#[tokio::test]
async fn update_routing_preserves_content_edits_and_the_file_source() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // A routing flag alongside a content edit sends both.
    let body = update_body(
        &hub,
        &url,
        &["--title", "Renamed", "--preferred-role", "gpu"],
    )
    .await;
    assert_eq!(body["title"], "Renamed");
    assert_eq!(body["routing"]["preferredRole"], "gpu");
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000A");

    // `--file` supplies the base routing; a routing flag overrides one field of it.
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
            "wkr_00000000000D",
        ],
    )
    .await;
    assert_eq!(body["routing"]["requiredCapabilities"], json!(["shell"]));
    assert_eq!(body["routing"]["preferredRole"], "from-file");
    assert_eq!(body["routing"]["preferredWorkerId"], "wkr_00000000000D");

    // With no routing flag, a content-only edit never reads or rewrites routing.
    let _ = ok(&["tasks", "update", "task_01", "--title", "Only"], &url).await;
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
                "tasks",
                "update",
                "task_01",
                "--preferred-executor-kind",
                "bogus",
            ],
            "--preferred-executor-kind",
        ),
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--preferred-worker-id",
                "not-a-worker",
            ],
            "--preferred-worker-id",
        ),
        (
            vec!["tasks", "update", "task_01", "--capability", "Bad_Name"],
            "--capability",
        ),
        (
            vec!["tasks", "update", "task_01", "--preferred-role", ""],
            "--preferred-role",
        ),
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--preferred-role",
                "gpu",
                "--clear-preferred-role",
            ],
            "cannot be combined",
        ),
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--capability",
                "gpu",
                "--clear-capabilities",
            ],
            "cannot be combined",
        ),
        (
            vec![
                "tasks",
                "update",
                "task_01",
                "--preferred-worker-id",
                "wkr_00000000000A",
                "--clear-preferred-worker",
            ],
            "cannot be combined",
        ),
        (vec!["tasks", "update", "task_01"], "at least one"),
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

/// Run one `tasks update` against the stub and return the recorded update request body.
///
/// A routing edit reads the Task first, so the body is the last of the recorded calls.
async fn update_body(hub: &Hub, url: &str, args: &[&str]) -> Value {
    let mut full = vec!["tasks", "update", "task_01"];
    full.extend_from_slice(args);
    let _ = ok(&full, url).await;
    hub.all().pop().unwrap().body
}
