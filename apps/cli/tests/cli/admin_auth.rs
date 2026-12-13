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
async fn login_reports_terminal_device_states_instead_of_cursor_expiry() {
    for (reply, code) in [
        (DeviceTokenReply::Expired, "DeviceAuthorizationExpired"),
        (DeviceTokenReply::Consumed, "DeviceAuthorizationConsumed"),
    ] {
        let hub = Hub::default();
        *hub.device_token_reply.lock().unwrap() = reply;
        let url = start(hub).await;
        let home = short_worker_home("worker-bearer", &url);

        let (status, _out, err) = run_with_home(&["login"], &url, None, home.path()).await;
        assert_eq!(status, ExitCode::from(1u8), "{err}");
        assert!(err.contains(code), "{err}");
        assert!(
            !err.contains("event cursor"),
            "a terminal device code must not be reported as cursor expiry: {err}"
        );
    }
}

/// `--json login` keeps the approval instructions visible but off `stdout`, so the success
/// path emits exactly one JSON object and a terminal failure emits none.
#[tokio::test]
async fn a_json_login_emits_one_stdout_object_and_progress_on_stderr() {
    let hub = Hub::default();
    let url = start(hub).await;
    let home = short_worker_home("worker-bearer", &url);

    let (status, out, err) = run_with_home(&["--json", "login"], &url, None, home.path()).await;
    assert_eq!(status, ExitCode::SUCCESS, "{err}");
    // Exactly one JSON object on stdout, carrying the terminal-approved identity.
    let receipt: Value = serde_json::from_str(out.trim()).expect("stdout is one JSON object");
    assert_eq!(receipt["hubOrigin"], Value::String(url.clone()));
    assert_eq!(receipt["credentialId"], "adm_login");
    assert!(
        !out.contains("Waiting for approval"),
        "progress must not corrupt the JSON result: {out}"
    );
    // The operator still sees the approval instructions, plus the user code, on stderr.
    assert!(err.contains("Waiting for approval"), "{err}");
    assert!(err.contains("User code"), "{err}");
    // Neither the device code nor the issued credential is ever rendered.
    assert!(!out.contains("device-secret") && !err.contains("device-secret"));
    assert!(!out.contains("new-admin-token") && !err.contains("new-admin-token"));

    // Every terminal failure writes no stdout at all and keeps the structured error object
    // as the final stderr line (the approval instructions precede it on the same stream).
    for (reply, code) in [
        (DeviceTokenReply::Expired, "DeviceAuthorizationExpired"),
        (DeviceTokenReply::Consumed, "DeviceAuthorizationConsumed"),
        (DeviceTokenReply::Denied, "DeviceAuthorizationDenied"),
    ] {
        let hub = Hub::default();
        *hub.device_token_reply.lock().unwrap() = reply;
        let url = start(hub).await;
        let (status, out, err) = run_with_home(&["--json", "login"], &url, None, home.path()).await;
        assert_eq!(status, ExitCode::from(1u8), "{code}: {err}");
        assert!(
            out.is_empty(),
            "{code}: failure leaves no partial success on stdout: {out}"
        );
        // The progress lines are human text; the structured object is the last line.
        assert!(
            err.contains("Waiting for approval"),
            "{code}: the operator still sees progress on stderr: {err}"
        );
        let last = err.lines().last().expect("{code}: an error line");
        let error: Value = serde_json::from_str(last).expect("{code}: one structured error object");
        assert_eq!(error["error"]["code"], "RuntimeError", "{code}: {err}");
        assert!(err.contains(code), "{code}: {err}");
        // The device code and any credential never appear on either stream.
        assert!(
            !out.contains("device-secret") && !err.contains("device-secret"),
            "{code}: the device code stays in memory"
        );
        assert!(
            !out.contains("new-admin-token") && !err.contains("new-admin-token"),
            "{code}: no credential is rendered on failure"
        );
    }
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
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), url, "{{SECRET_hxhw2ihd}}");
    assert!(home.path().join("credentials.json").exists());

    let (code, _, err) = run_with_home(&["logout"], url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(!home.path().join("credentials.json").exists());
    assert!(home.path().join("worker/credentials.json").exists());
}

/// `--json` is a stable output contract for the credential-lifecycle commands too: an
/// approval, denial, revocation, or logout prints one JSON object, never prose.
#[tokio::test]
async fn credential_lifecycle_commands_honour_the_json_output_contract() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, out, err) = run_with_home(
        &["--json", "approve", "device:req_1"],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let approved: Value = serde_json::from_str(&out).expect("approve emits JSON");
    assert_eq!(approved["requestId"], "req_1");
    assert_eq!(approved["approval"], "approved");

    let (code, out, err) =
        run_with_home(&["--json", "deny", "device:req_1"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let denied: Value = serde_json::from_str(&out).expect("deny emits JSON");
    assert_eq!(denied["approval"], "denied");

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
async fn local_devices_fails_closed_without_a_socket_and_never_uses_http() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, _, err) = run_with_home(
        &["list", "devices", "--local"],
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
            vec!["list", "devices", "--local"],
            "devices_list",
            json!({
                "operation": "devices_list",
                "ok": true,
                "message": "ok",
                "requests": [{"requestId":"req_1","userCode":"ABCDEFGH","createdAtMs":1,"expiresAtMs":2}],
                "credentials": [{"credentialId":"adm_1","createdAtMs":1}],
            }),
            "req_1",
        ),
        (
            vec!["approve", "device:req_1", "--local"],
            "device_request_approve",
            json!({
                "operation": "device_request_approve",
                "ok": true,
                "message": "approved",
            }),
            "approved",
        ),
        (
            vec!["deny", "device:req_1", "--local"],
            "device_request_deny",
            json!({
                "operation": "device_request_deny",
                "ok": true,
                "message": "denied",
            }),
            "denied",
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
async fn devices_list_shows_issued_credentials_and_revoke_uses_the_listed_id() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "{{SECRET_hxhw2ihd}}");

    let (code, out, err) =
        run_with_home(&["--json", "list", "devices"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let listed: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(listed["requests"][0]["requestId"], "req_1");
    assert_eq!(listed["credentials"][0]["credentialId"], "adm_1");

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
