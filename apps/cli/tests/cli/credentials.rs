//! Credential selection and fail-closed behavior.

use crate::support::*;

#[tokio::test]
async fn worker_tier_commands_use_the_worker_credential_and_admin_commands_do_not() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer");

    // A read/coordination command with no Admin token falls back to the Worker credential.
    let (code, _, err) = run_with_home(&["tasks", "list"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert_eq!(
        hub.all().pop().unwrap().authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
    // Capability listing is any authenticated tier, so the Worker credential is enough.
    let (code, _, err) = run_with_home(&["capabilities", "list"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");

    // An Admin-only command never downgrades to the Worker credential.
    let (code, _, err) = run_with_home(
        &[
            "workers",
            "update",
            "wkr_000000000000",
            "--permission-tier",
            "owner",
        ],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("MYRLET_ADMIN_TOKEN"), "{err}");

    // With the Admin token present the same command is allowed.
    let (code, out, err) = run_with_home(
        &[
            "--json",
            "workers",
            "update",
            "wkr_000000000000",
            "--permission-tier",
            "owner",
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let response: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(response["permissionTier"], "owner");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PATCH");
    assert_eq!(recorded.path, "/v1/workers/wkr_000000000000");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer admin-token")
    );
    assert_eq!(recorded.body["permissionTier"], "owner");
}

#[tokio::test]
async fn worker_commands_fail_closed_without_any_credential() {
    let url = start(Hub::default()).await;
    let (code, _, err) = run(&["tasks", "list"], Some(&url), None).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("MYRLET_HOME"), "{err}");
    // A missing credential file is a runtime failure, never a silent anonymous request.
    let home = tempfile::tempdir().unwrap();
    myrlet_protocol::ensure_private_dir(home.path()).unwrap();
    myrlet_protocol::ensure_private_dir(&home.path().join("worker")).unwrap();
    let (code, _, err) = run_with_home(&["tasks", "list"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8));
    assert!(err.contains("credential"), "{err}");
}
