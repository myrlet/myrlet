//! Credential selection and fail-closed behavior.

use crate::support::*;

#[tokio::test]
async fn worker_tier_commands_use_the_worker_credential_and_admin_commands_do_not() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    // A read/coordination command with no Admin token falls back to the Worker credential.
    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert_eq!(
        hub.all().pop().unwrap().authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
    // Capability listing is any authenticated tier, so the Worker credential is enough.
    let (code, _, err) = run_with_home(&["list", "capabilities"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");

    // An Admin-only command never downgrades to the Worker credential.
    let (code, _, err) = run_with_home(
        &[
            "update",
            "worker:0000000000000000",
            "--permission-tier",
            "owner",
        ],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("Admin credential"), "{err}");

    // With an explicit Admin override the same command is allowed.
    let (code, out, err) = run_with_home(
        &[
            "--json",
            "update",
            "worker:0000000000000000",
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
    assert_eq!(recorded.path, "/v1/workers/0000000000000000");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer admin-token")
    );
}

/// Every Admin-only command family refuses a Worker credential without sending a request.
#[tokio::test]
async fn admin_commands_never_send_a_worker_credential() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let prompt = dir.path().join("hub.md");
    std::fs::write(&prompt, "# Hub\n").unwrap();

    for args in [
        vec!["list", "devices"],
        vec!["create", "space:ops", "--name", "Ops"],
        vec!["create", "capability:docker", "--description", "containers"],
        vec!["delete", "space:ops"],
        vec!["delete", "prompt:hub"],
        vec!["delete", "capability:docker"],
        vec!["update", "space:ops", "--name", "Ops"],
        vec!["update", "prompt:hub", "--file", prompt.to_str().unwrap()],
        vec!["update", "policy", "--auto-approve", "true"],
        vec!["enroll"],
        vec!["approve", "worker:0000000000000000"],
        vec!["approve", "device:req_1"],
        vec!["deny", "device:req_1"],
        vec!["rotate", "worker:0000000000000000"],
        vec!["rotate", "webtoken"],
        vec!["revoke", "worker:0000000000000000"],
        vec!["revoke", "credential:adm_1"],
    ] {
        let (code, _, err) = run_with_home(&args, &url, None, home.path()).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("Admin credential"), "{args:?}: {err}");
    }
    assert!(
        hub.all().is_empty(),
        "Admin-only commands never send a Worker credential: {:?}",
        hub.all()
    );
}

#[tokio::test]
async fn worker_commands_fail_closed_without_any_credential() {
    let url = start(Hub::default()).await;
    let (code, _, err) = run(&["list", "tasks"], Some(&url), None).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("MYRLET_HOME"), "{err}");
    let home = private_tempdir();
    protocol::ensure_private_dir(home.path()).unwrap();
    protocol::ensure_private_dir(&home.path().join("worker")).unwrap();
    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8));
    assert!(err.contains("credential"), "{err}");
}

#[tokio::test]
async fn a_worker_binding_never_crosses_origins() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", "https://other.example");
    let (code, _, error) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_ne!(code, ExitCode::SUCCESS);
    assert!(error.contains("different Hub origin"));
    assert!(hub.all().is_empty());
}
