//! Worker administration and capability catalog commands.

use crate::support::*;

#[tokio::test]
async fn update_worker_sets_each_present_attribute() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(
        &[
            "update",
            "worker:0000000000000000",
            "--permission-tier",
            "owner",
            "--name",
            "Builder",
            "--draining",
            "true",
        ],
        &url,
    )
    .await;
    assert!(human.contains("PermissionTier: owner"), "{human}");
    assert!(human.contains("Name: Builder"), "{human}");
    assert!(human.contains("Draining: true"), "{human}");
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.method, "PATCH");
    assert_eq!(patch.path, "/v1/workers/0000000000000000");
    assert_eq!(patch.body["permissionTier"], "owner");
    assert_eq!(patch.body["name"], "Builder");
    assert_eq!(patch.body["draining"], true);
    assert!(patch.body.get("roles").is_none());

    // `--name` alone leaves the tier untouched (absent, not null).
    let _ = ok(
        &["update", "worker:0000000000000000", "--name", "Rename"],
        &url,
    )
    .await;
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.body["name"], "Rename");
    assert!(patch.body.get("permissionTier").is_none());
    assert!(patch.body.get("draining").is_none());
    assert!(patch.body.get("roles").is_none());

    // `--draining` alone toggles the Hub-side switch and the list/detail views show it.
    let (human, _) = ok(
        &["update", "worker:0000000000000000", "--draining", "false"],
        &url,
    )
    .await;
    assert!(human.contains("Draining: false"), "{human}");
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.body["draining"], false);
    assert!(patch.body.get("permissionTier").is_none());
    assert!(patch.body.get("name").is_none());

    let (listed, _) = ok(&["list", "workers"], &url).await;
    assert!(listed.contains("DRAINING"), "{listed}");
    let (shown, _) = ok(&["show", "worker:0000000000000000"], &url).await;
    assert!(shown.contains("Draining: false"), "{shown}");

    let (code, _, err) = ok_err(&["update", "worker:0000000000000000"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--permission-tier"), "{err}");
    let (code, _, err) = ok_err(
        &[
            "update",
            "worker:0000000000000000",
            "--permission-tier",
            "admin",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("possible values: worker, owner"), "{err}");
    let (code, _, _) = ok_err(
        &["update", "worker:0000000000000000", "--role", "gpu"],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "--role is removed");
}

#[tokio::test]
async fn capabilities_list_create_and_delete() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["list", "capabilities"], &url).await;
    assert!(human.contains("docker"), "{human}");
    assert!(human.contains("run containers"), "{human}");

    let (added, _) = ok(
        &[
            "create",
            "capability:xcode",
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

    let (removed, _) = ok(&["delete", "capability:xcode"], &url).await;
    assert!(removed.contains("Removed capability xcode"), "{removed}");
    let remove = hub.all().pop().unwrap();
    assert_eq!(remove.method, "DELETE");
    assert_eq!(remove.path, "/v1/capabilities/xcode");

    let (code, _, err) = ok_err(&["create", "capability:xcode"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--description"), "{err}");
}

#[tokio::test]
async fn cancel_sends_one_request_with_a_worker_bearer_token() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, _, err) =
        run_with_home(&["cancel", "QD4DP96DK78W5V6Z"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "a cancel sends exactly one request");
    assert_eq!(requests[0].path, "/v1/tasks/QD4DP96DK78W5V6Z/cancel");
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
}

#[tokio::test]
async fn cancel_surfaces_the_hub_forbidden_response() {
    let hub = Hub::with_cancel_reply(CancelReply::Forbidden);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, _, err) =
        run_with_home(&["cancel", "QD4DP96DK78W5V6Z"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(
        err.contains(
            "Hub returned 403 (Forbidden): the owner or admin tier is required for Task management"
        ),
        "{err}"
    );
    let requests = hub.all();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0].path, "/v1/tasks/QD4DP96DK78W5V6Z/cancel");
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
}

#[tokio::test]
async fn hub_error_details_are_appended_to_human_output() {
    let hub = Hub::with_cancel_reply(CancelReply::InvalidInput);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, _, err) =
        run_with_home(&["cancel", "QD4DP96DK78W5V6Z"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(
        err.contains("Hub returned 400 (InvalidInput): the reason is too long"),
        "{err}"
    );
    assert!(err.contains("hint: keep it under 2000 characters"), "{err}");
    assert!(err.contains("field: reason"), "{err}");
    assert!(err.contains("param: reason"), "{err}");
    assert!(!err.contains("worker-bearer"), "{err}");
}
