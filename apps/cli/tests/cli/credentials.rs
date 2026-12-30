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
        vec!["list", "credentials"],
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
async fn worker_mode_logout_is_refused_and_preserves_the_admin_credential() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "adm_saved");

    let (code, _, err) = run_with_home_env(&["logout"], &url, home.path(), &[WORKER_MODE]).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("logout"), "{err}");
    assert!(err.contains("MYRLET_CREDENTIAL_MODE=worker"), "{err}");
    assert!(
        home.path().join("credentials.json").exists(),
        "Worker-mode logout must not delete the operator's Admin credential file"
    );
    let admin = protocol::load_admin_credentials(&home.path().join("credentials.json")).unwrap();
    assert_eq!(admin.token, "stored-admin-token");
    assert!(home.path().join("worker/credentials.json").exists());
    assert!(hub.all().is_empty(), "logout is local and sends nothing");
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

const WORKER_MODE: (&str, &str) = ("MYRLET_CREDENTIAL_MODE", "worker");

#[tokio::test]
async fn worker_mode_uses_only_the_worker_credential_even_with_admin_sources() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) =
        run_with_home_env(&["list", "tasks"], &url, home.path(), &[WORKER_MODE]).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");

    let (code, _, err) = run_with_home_env(
        &["list", "tasks"],
        &url,
        home.path(),
        &[WORKER_MODE, ("MYRLET_ADMIN_TOKEN", "override-token")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");

    let sent = hub.all();
    assert_eq!(sent.len(), 2);
    assert!(
        sent.iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer worker-bearer")),
        "Worker mode must ignore both Admin sources: {sent:?}"
    );

    let (code, _, err) = run_with_home_env(
        &["enroll"],
        &url,
        home.path(),
        &[WORKER_MODE, ("MYRLET_ADMIN_TOKEN", "override-token")],
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("Admin credential"), "{err}");
    assert_eq!(hub.all().len(), 2, "an Admin command sends nothing");
}

#[tokio::test]
async fn worker_mode_fails_closed_when_the_worker_credential_is_missing_or_invalid() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");
    std::fs::remove_file(home.path().join("worker/credentials.json")).unwrap();

    let extras = [WORKER_MODE, ("MYRLET_ADMIN_TOKEN", "override-token")];
    let (code, _, err) = run_with_home_env(&["list", "tasks"], &url, home.path(), &extras).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("MYRLET_CREDENTIAL_MODE=worker"), "{err}");
    assert!(err.contains("no Worker credential"), "{err}");

    let (code, _, err) = run_with_home_env(&["--json", "whoami"], &url, home.path(), &extras).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("MYRLET_CREDENTIAL_MODE=worker"), "{err}");
    assert!(
        hub.all().is_empty(),
        "missing Worker credential must not use Admin"
    );

    protocol::write_private_file_atomic(
        &home.path().join("worker/credentials.json"),
        b"{\"hubOrigin\":",
    )
    .unwrap();
    let (code, _, err) = run_with_home_env(&["list", "tasks"], &url, home.path(), &extras).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("MYRLET_CREDENTIAL_MODE=worker"), "{err}");
    assert!(
        hub.all().is_empty(),
        "invalid Worker credential must not use Admin"
    );
}

#[tokio::test]
async fn worker_mode_refuses_a_mismatched_worker_binding_without_admin_fallback() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", "https://other.example");
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home_env(
        &["list", "tasks"],
        &url,
        home.path(),
        &[WORKER_MODE, ("MYRLET_ADMIN_TOKEN", "override-token")],
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("MYRLET_CREDENTIAL_MODE=worker"), "{err}");
    assert!(err.contains("different Hub origin"), "{err}");
    assert!(
        hub.all().is_empty(),
        "mismatched Worker binding must not use Admin"
    );
}

#[tokio::test]
async fn worker_mode_whoami_reports_the_worker_identity_without_sending_it() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, out, err) = run_with_home_env(
        &["--json", "whoami"],
        &url,
        home.path(),
        &[WORKER_MODE, ("MYRLET_ADMIN_TOKEN", "override-token")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialSource"], "worker/credentials.json");
    assert!(status["credentialId"].is_null(), "{out}");
    assert_eq!(status["workerId"], "0000000000000000");
    assert_eq!(status["hubOrigin"], url);
    assert!(!out.contains("worker-bearer"));
    assert!(hub.all().is_empty(), "whoami never sends the credential");

    let (code, out, err) = run_with_home_env(
        &["whoami"],
        &url,
        home.path(),
        &[WORKER_MODE, ("MYRLET_ADMIN_TOKEN", "override-token")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("Worker ID:     0000000000000000"), "{out}");
    assert!(!out.contains("Credential ID:"), "{out}");
    assert!(!out.contains("worker-bearer"));
    assert!(hub.all().is_empty(), "whoami never sends the credential");
}

#[tokio::test]
async fn normal_whoami_reports_the_worker_identity_without_sending_it() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, out, err) = run_with_home(&["--json", "whoami"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialSource"], "worker/credentials.json");
    assert!(status["credentialId"].is_null(), "{out}");
    assert_eq!(status["workerId"], "0000000000000000");
    assert_eq!(status["hubOrigin"], url);
    assert!(!out.contains("worker-bearer"));

    let (code, out, err) = run_with_home(&["whoami"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("Worker ID:     0000000000000000"), "{out}");
    assert!(!out.contains("Credential ID:"), "{out}");
    assert!(!out.contains("worker-bearer"));
    assert!(hub.all().is_empty(), "whoami never sends the credential");
}

#[cfg(unix)]
#[tokio::test]
async fn normal_whoami_falls_back_to_worker_when_admin_file_is_unreadable() {
    use std::os::unix::fs::PermissionsExt;

    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let path = home.path().join("credentials.json");
    std::fs::write(&path, b"{}").unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

    let (code, out, err) = run_with_home(&["--json", "whoami"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialSource"], "worker/credentials.json");
    assert!(status["credentialId"].is_null(), "{out}");
    assert_eq!(status["workerId"], "0000000000000000");
    assert_eq!(status["hubOrigin"], url);
    assert!(hub.all().is_empty(), "whoami never sends the credential");
}

#[tokio::test]
async fn normal_whoami_does_not_downgrade_a_malformed_admin_credential() {
    let url = start(Hub::default()).await;
    let home = short_worker_home("worker-bearer", &url);
    let path = home.path().join("credentials.json");
    std::fs::write(&path, b"{}").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    let (code, out, err) = run_with_home(&["--json", "whoami"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialSource"], "none");
    assert!(status["credentialId"].is_null(), "{out}");
    assert!(status["workerId"].is_null(), "{out}");
    assert_eq!(status["hubOrigin"], url);
}

#[tokio::test]
async fn worker_only_installation_works_with_and_without_worker_mode() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, _, err) = run_with_home_env(&["list", "tasks"], &url, home.path(), &[]).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let (code, _, err) =
        run_with_home_env(&["list", "tasks"], &url, home.path(), &[WORKER_MODE]).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");

    let sent = hub.all();
    assert_eq!(sent.len(), 2);
    assert!(
        sent.iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer worker-bearer")),
        "a Worker-only installation keeps its Worker credential: {sent:?}"
    );
}

#[tokio::test]
async fn an_unknown_credential_mode_fails_closed_without_any_request() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home_env(
        &["list", "tasks"],
        &url,
        home.path(),
        &[("MYRLET_CREDENTIAL_MODE", "admin")],
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("MYRLET_CREDENTIAL_MODE"), "{err}");
    assert!(hub.all().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn worker_credential_file_and_directory_must_be_private() {
    use std::os::unix::fs::PermissionsExt;

    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let file_home = short_worker_home("worker-secret-token", &url);
    std::fs::set_permissions(
        file_home.path().join("worker/credentials.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let (code, out, err) = run_with_home(&["list", "tasks"], &url, None, file_home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("accessible by group or others"), "{err}");
    assert!(err.contains("mode 644"), "{err}");
    assert!(!out.contains("worker-secret-token") && !err.contains("worker-secret-token"));
    assert!(hub.all().is_empty());

    let dir_home = short_worker_home("worker-secret-token", &url);
    std::fs::set_permissions(
        dir_home.path().join("worker"),
        std::fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    let (code, out, err) = run_with_home(&["list", "tasks"], &url, None, dir_home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("accessible by group or others"), "{err}");
    assert!(err.contains("mode 755"), "{err}");
    assert!(!out.contains("worker-secret-token") && !err.contains("worker-secret-token"));
    assert!(hub.all().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_worker_credential_is_refused_without_leaking_the_bearer() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = private_tempdir();
    protocol::ensure_private_dir(&home.path().join("worker")).unwrap();
    let target_dir = private_tempdir();
    let target = target_dir.path().join("real-worker.json");
    save_credentials(&target, "worker-secret-token", &url);
    std::os::unix::fs::symlink(&target, home.path().join("worker/credentials.json")).unwrap();

    let (code, out, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("symlink"), "{err}");
    assert!(!out.contains("worker-secret-token") && !err.contains("worker-secret-token"));
    assert!(hub.all().is_empty());
}

#[tokio::test]
async fn invalid_hub_urls_are_rejected_before_any_credential_is_sent_or_echoed() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "adm_stored");
    let port = url.rsplit(':').next().unwrap();
    let secret = "invalid-url-admin-secret";

    for bad in [
        format!("http://{secret}@127.0.0.1:{port}"),
        format!("ftp://hub.example/{secret}"),
        format!("not-a-url/{secret}"),
        "http://".to_string(),
    ] {
        let (code, out, err) = run_with_home_env(
            &["--json", "list", "tasks"],
            &url,
            home.path(),
            &[
                ("MYRLET_HUB_URL", bad.as_str()),
                ("MYRLET_ADMIN_TOKEN", secret),
            ],
        )
        .await;
        assert_eq!(code, ExitCode::from(2u8), "{bad}: {err}");
        assert!(out.is_empty(), "{bad}: {out}");
        assert!(err.contains("Hub URL"), "{bad}: {err}");
        assert!(
            !out.contains(secret) && !err.contains(secret),
            "{bad}: {err}"
        );
        assert!(!err.contains("not-a-url"), "{bad}: {err}");
    }
    assert!(hub.all().is_empty(), "invalid origins never reach a Hub");
}
