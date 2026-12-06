//! Worker administration and capability catalog commands.

use crate::support::*;

#[tokio::test]
async fn workers_update_sets_each_present_attribute() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(
        &[
            "workers",
            "update",
            "wkr_000000000000",
            "--permission-tier",
            "owner",
            "--name",
            "Builder",
            "--role",
            "gpu",
            "--role",
            "coding",
        ],
        &url,
    )
    .await;
    assert!(human.contains("PermissionTier: owner"), "{human}");
    assert!(human.contains("Name: Builder"), "{human}");
    assert!(human.contains("Roles: gpu, coding"), "{human}");
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.method, "PATCH");
    assert_eq!(patch.path, "/v1/workers/wkr_000000000000");
    assert_eq!(patch.body["permissionTier"], "owner");
    assert_eq!(patch.body["name"], "Builder");
    assert_eq!(patch.body["roles"], json!(["gpu", "coding"]));

    // `--name` alone leaves the tier and roles untouched (absent, not null).
    let _ = ok(
        &["workers", "update", "wkr_000000000000", "--name", "Rename"],
        &url,
    )
    .await;
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.body["name"], "Rename");
    assert!(patch.body["permissionTier"].is_null());
    assert!(patch.body["roles"].is_null());

    // An update with no attribute, or an invalid tier, is a usage error.
    let (code, _, err) = ok_err(&["workers", "update", "wkr_000000000000"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--permission-tier"), "{err}");
    let (code, _, err) = ok_err(
        &[
            "workers",
            "update",
            "wkr_000000000000",
            "--permission-tier",
            "admin",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("worker or owner"), "{err}");
}

#[tokio::test]
async fn capabilities_list_add_and_remove() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["capabilities", "list"], &url).await;
    assert!(human.contains("docker"), "{human}");
    assert!(human.contains("run containers"), "{human}");

    let (added, _) = ok(
        &[
            "capabilities",
            "add",
            "xcode",
            "--description",
            "macOS Xcode tooling",
        ],
        &url,
    )
    .await;
    assert!(added.contains("Added capability xcode"), "{added}");
    let create = hub.all().pop().unwrap();
    assert_eq!(create.method, "POST");
    assert_eq!(create.path, "/v1/capabilities");
    assert_eq!(create.body["name"], "xcode");
    assert_eq!(create.body["description"], "macOS Xcode tooling");

    let (removed, _) = ok(&["capabilities", "remove", "xcode"], &url).await;
    assert!(removed.contains("Removed capability xcode"), "{removed}");
    let remove = hub.all().pop().unwrap();
    assert_eq!(remove.method, "DELETE");
    assert_eq!(remove.path, "/v1/capabilities/xcode");

    let (code, _, err) = ok_err(&["capabilities", "add", "xcode"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--description"), "{err}");
}

#[tokio::test]
async fn cancel_sends_one_request_with_a_worker_bearer_token() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");

    let (code, _, err) = run_with_home(
        &["tasks", "cancel", "task_related"],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "a cancel sends exactly one request");
    assert_eq!(requests[0].path, "/v1/tasks/task_related/cancel");
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
}

#[tokio::test]
async fn cancel_surfaces_the_hub_forbidden_response() {
    let hub = Hub::with_cancel_reply(CancelReply::Forbidden);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");

    let (code, _, err) = run_with_home(
        &["tasks", "cancel", "task_related"],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(
        err.contains(
            "Hub returned 403 (Forbidden): the owner or admin tier is required for coordination"
        ),
        "{err}"
    );
    let requests = hub.all();
    assert_eq!(
        requests.len(),
        1,
        "a denied cancel sends exactly one request"
    );
    assert_eq!(requests[0].path, "/v1/tasks/task_related/cancel");
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
}

#[tokio::test]
async fn hub_error_details_are_appended_to_human_output() {
    let hub = Hub::with_cancel_reply(CancelReply::InvalidInput);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");

    let (code, _, err) = run_with_home(
        &["tasks", "cancel", "task_related"],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(
        err.contains("Hub returned 400 (InvalidInput): the reason is too long"),
        "{err}"
    );
    assert!(err.contains("hint: keep it under 2000 characters"), "{err}");
    assert!(err.contains("field: reason"), "{err}");
    assert!(err.contains("param: reason"), "{err}");
    // The connection credential is never echoed alongside the error details.
    assert!(!err.contains("worker-bearer"), "{err}");
}
