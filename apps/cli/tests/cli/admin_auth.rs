//! Admin credential selection, Hub binding, and local credential lifecycle.

use protocol::{save_admin_credentials, AdminCredentials};

use crate::support::*;

/// Write an Admin credential file at the root of `home`, bound to `hub_origin`.
fn save_admin(home: &std::path::Path, hub_origin: &str, credential_id: &str) {
    let credentials = AdminCredentials {
        hub_origin: hub_origin.to_string(),
        credential_id: credential_id.to_string(),
        token: "stored-admin-token".to_string(),
    };
    save_admin_credentials(&home.join("credentials.json"), &credentials).unwrap();
}

#[tokio::test]
async fn login_stores_an_issued_credential_and_never_prints_the_secret() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, out, err) = run_with_home(
        &[
            "--json",
            "login",
            "--token",
            "issued-admin-token",
            "--credential-id",
            "adm_issued",
        ],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(out.trim()).expect("stdout is one JSON object");
    assert_eq!(receipt["hubOrigin"], Value::String(url.clone()));
    assert_eq!(receipt["credentialId"], "adm_issued");
    assert!(!out.contains("issued-admin-token") && !err.contains("issued-admin-token"));
    // The credential was validated against the Hub before being written 0600.
    let println_requests: Vec<_> = hub
        .all()
        .into_iter()
        .filter(|request| request.path == "/v1/admin/credentials")
        .collect();
    assert!(!println_requests.is_empty());
    let stored = protocol::load_admin_credentials(&home.path().join("credentials.json")).unwrap();
    assert_eq!(stored.credential_id, "adm_issued");
    assert_eq!(stored.token, "issued-admin-token");
    assert_eq!(stored.hub_origin, url);
}

#[tokio::test]
async fn login_requires_a_credential_id_with_an_explicit_token() {
    let url = start(Hub::default()).await;
    let home = short_worker_home("worker-bearer", &url);
    let (code, _out, err) = run_with_home(
        &["--json", "login", "--token", "issued-admin-token"],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("credential-id"), "{err}");
    assert!(!home.path().join("credentials.json").exists());
}

#[tokio::test]
async fn login_local_issues_a_per_device_credential_over_the_local_socket() {
    let url = "http://127.0.0.1:1";
    let home = short_worker_home("worker-bearer", url);
    let reply = json!({
        "operation": "credential_issue",
        "ok": true,
        "message": "issued",
        "adminCredential": { "credentialId": "adm_local", "credential": "local-issued-token" },
    });
    let server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) =
        run_with_home(&["--json", "login", "--local"], url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(receipt["credentialId"], "adm_local");
    let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(request["operation"], "credential_issue");
    let stored = protocol::load_admin_credentials(&home.path().join("credentials.json")).unwrap();
    assert_eq!(stored.credential_id, "adm_local");
    assert_eq!(stored.token, "local-issued-token");
    assert!(!out.contains("local-issued-token") && !err.contains("local-issued-token"));
}

#[tokio::test]
async fn a_readable_root_credential_is_preferred_over_the_worker_file() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer stored-admin-token")
    );
}

#[tokio::test]
async fn an_unreadable_admin_file_falls_back_to_the_worker_credential() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let path = home.path().join("credentials.json");
    std::fs::write(&path, b"{}").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer worker-bearer")
    );

    // An Admin-only command never downgrades to the Worker credential.
    let (code, _, err) = run_with_home(&["enroll"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("Admin credential"), "{err}");
}

#[tokio::test]
async fn a_malformed_root_credential_fails_closed_instead_of_downgrading() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let path = home.path().join("credentials.json");
    std::fs::write(&path, br#"{"hubOrigin":"http://127.0.0.1:9"}"#).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("credential"), "{err}");
    assert!(hub.all().is_empty(), "{:?}", hub.all());
}

#[tokio::test]
async fn a_stored_admin_credential_sends_only_the_real_request() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let sent = hub.all();
    assert!(
        sent.iter().all(|request| request.path != "/v1/health"),
        "a stored Admin request must not probe health: {sent:?}"
    );
    assert!(
        sent.iter()
            .all(|request| request.authorization.as_deref() == Some("Bearer stored-admin-token")),
        "the stored credential is sent to the configured origin: {sent:?}"
    );
}

#[tokio::test]
async fn a_credential_bound_to_another_origin_is_refused_locally() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), "http://127.0.0.1:9", "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("bound to"), "{err}");
    assert!(hub.all().is_empty(), "no credential may be forwarded");
}

#[tokio::test]
async fn the_explicit_override_wins_and_is_not_forwarded_to_another_origin() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, _, err) = run_with_home(
        &["list", "tasks"],
        &url,
        Some("override-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer override-token")
    );
}

#[tokio::test]
async fn logout_clears_the_local_admin_credential_only() {
    let url = "http://127.0.0.1:1";
    let home = short_worker_home("worker-bearer", url);
    save_admin(home.path(), url, "{{SECRET_hxhw2ihd}}");
    assert!(home.path().join("credentials.json").exists());

    let (code, _, err) = run_with_home(&["logout"], url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(!home.path().join("credentials.json").exists());
    assert!(home.path().join("worker/credentials.json").exists());
}

/// `--json` is a stable output contract for the credential-lifecycle commands too: a
/// revocation or logout prints one JSON object, never prose.
#[tokio::test]
async fn credential_lifecycle_commands_honour_the_json_output_contract() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, out, err) = run_with_home(
        &["--json", "revoke", "credential:adm_1"],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let revoked: Value = serde_json::from_str(&out).expect("revoke emits JSON");
    assert_eq!(revoked["credentialId"], "adm_1");
    assert_eq!(revoked["revoked"], true);

    let (code, out, err) = run_with_home(&["--json", "logout"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let logged_out: Value = serde_json::from_str(&out).expect("logout emits JSON");
    assert_eq!(logged_out["removed"], true);
}

#[tokio::test]
async fn whoami_does_not_mix_an_override_with_the_stored_identity() {
    let home = short_worker_home("worker-bearer", "https://old.example");
    save_admin(home.path(), "https://old.example", "old-id");
    let (code, out, err) = run_with_home(
        &["--json", "whoami"],
        "https://NEW.example:443/",
        Some("fixture-override"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialSource"], "MYRLET_ADMIN_TOKEN");
    assert_eq!(status["hubOrigin"], "https://new.example");
    assert!(status["credentialId"].is_null());
    assert!(!out.contains("fixture-override"));
}

#[tokio::test]
async fn whoami_reports_the_stored_credential_without_sending_it() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, out, err) = run_with_home(&["--json", "whoami"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialSource"], "credentials.json");
    assert!(hub.all().is_empty(), "whoami never sends the credential");
}

#[tokio::test]
async fn local_credentials_fail_closed_without_a_socket_and_never_use_http() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, _, err) = run_with_home(
        &["list", "credentials", "--local"],
        &url,
        Some("ignored-admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(
        err.contains("admin.sock") || err.contains("Hub-local Root"),
        "{err}"
    );
    assert!(hub.all().is_empty(), "{:?}", hub.all());
}

#[cfg(unix)]
#[tokio::test]
async fn every_local_root_operation_uses_the_socket_and_never_http() {
    let cases = [
        (
            vec!["list", "credentials", "--local"],
            "credentials_list",
            json!({
                "operation": "credentials_list",
                "ok": true,
                "message": "ok",
                "credentials": [{"credentialId":"adm_1","createdAtMs":1}],
            }),
            "adm_1",
        ),
        (
            vec!["revoke", "credential:adm_1", "--local"],
            "credential_revoke",
            json!({
                "operation": "credential_revoke",
                "ok": true,
                "message": "revoked",
            }),
            "revoked",
        ),
        (
            vec!["revoke", "--all", "--local"],
            "revoke_all",
            json!({
                "operation": "revoke_all",
                "ok": true,
                "message": "all revoked",
            }),
            "all revoked",
        ),
        (
            vec!["create", "webtoken", "--local"],
            "web_token_create",
            json!({
                "operation": "web_token_create",
                "ok": true,
                "message": "created",
                "webAdminToken": "tok_created",
            }),
            "tok_created",
        ),
        (
            vec!["rotate", "webtoken", "--local"],
            "web_token_rotate",
            json!({
                "operation": "web_token_rotate",
                "ok": true,
                "message": "rotated",
                "webAdminToken": "tok_rotated_local",
            }),
            "tok_rotated_local",
        ),
    ];
    for (args, operation, reply, needle) in cases {
        let hub = Hub::default();
        let url = start(hub.clone()).await;
        let home = short_worker_home("worker-bearer", &url);
        let server = serve_one_local_admin_request(home.path(), reply);
        let (code, out, err) =
            run_with_home(&args, &url, Some("ignored-admin-token"), home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {err}");
        assert!(out.contains(needle), "{args:?}: {out}");
        let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
        assert_eq!(request["operation"], operation, "{args:?}");
        assert!(hub.all().is_empty(), "{args:?} must never use HTTP");
    }
}

#[tokio::test]
async fn credentials_list_shows_issued_credentials_and_revoke_uses_the_listed_id() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, out, err) =
        run_with_home(&["--json", "list", "credentials"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let listed: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(listed[0]["credentialId"], "adm_1");

    let (code, _, err) =
        run_with_home(&["revoke", "credential:adm_1"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let revoked = hub
        .all()
        .into_iter()
        .find(|request| request.method == "DELETE")
        .expect("a DELETE request");
    assert_eq!(revoked.path, "/v1/admin/credentials/adm_1");
}
