//! Admin credential selection, Hub binding, and local credential lifecycle.

use crate::support::*;

#[tokio::test]
async fn login_reads_the_secret_from_stdin_and_derives_the_credential_id() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);

    let (code, out, err) = run_with_home_stdin(
        &["--json", "login"],
        &url,
        home.path(),
        "issued-admin-token\n",
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(out.trim()).expect("stdout is one JSON object");
    assert_eq!(receipt["hubOrigin"], Value::String(url.clone()));
    // The Hub list response identifies the credential the bearer represents.
    assert_eq!(receipt["credentialId"], "adm_1");
    assert!(!out.contains("issued-admin-token") && !err.contains("issued-admin-token"));
    let stored = protocol::load_admin_credentials(&home.path().join("credentials.json")).unwrap();
    assert_eq!(stored.credential_id, "adm_1");
    assert_eq!(stored.token, "issued-admin-token");
    assert_eq!(stored.hub_origin, url);
}

#[tokio::test]
async fn login_rejects_a_secret_passed_as_a_command_argument() {
    let url = start(Hub::default()).await;
    let home = short_worker_home("worker-bearer", &url);
    let (code, _out, err) = run_with_home(
        &["--json", "login", "--token", "leaked-secret"],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--token"), "{err}");
    assert!(!err.contains("leaked-secret"), "{err}");
    assert!(!home.path().join("credentials.json").exists());
}

#[tokio::test]
async fn login_without_a_stdin_secret_changes_nothing() {
    let url = start(Hub::default()).await;
    let home = short_worker_home("worker-bearer", &url);
    let (code, _out, err) = run_with_home_stdin(&["--json", "login"], &url, home.path(), "").await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(!home.path().join("credentials.json").exists());
}

#[tokio::test]
async fn create_credential_local_prints_a_new_credential_once() {
    let url = "http://127.0.0.1:1";
    let home = short_worker_home("worker-bearer", url);
    let reply = json!({
        "operation": "credential_issue",
        "ok": true,
        "message": "issued",
        "adminCredential": { "credentialId": "adm_local", "credential": "local-issued-token" },
    });
    let server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) = run_with_home(
        &["--json", "create", "credential", "--local"],
        url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(request["operation"], "credential_issue");
    let receipt: Value = serde_json::from_str(out.trim()).unwrap();
    assert_eq!(receipt["adminCredential"]["credentialId"], "adm_local");
    assert_eq!(
        receipt["adminCredential"]["credential"],
        "local-issued-token"
    );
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
    assert_eq!(status["credentialId"], "{{SECRET_hxhw2ihd}}");
    assert!(status["workerId"].is_null());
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

#[tokio::test]
async fn create_credential_remote_sends_tier_and_label_and_prints_once() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_admin(home.path(), &url, "adm_saved");
    let (code, out, err) = run_with_home(
        &[
            "--json",
            "create",
            "credential",
            "--tier",
            "owner",
            "--label",
            "ci bot",
        ],
        &url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(out.trim()).expect("JSON receipt");
    assert_eq!(receipt["credentialId"], "adm_issued");
    assert_eq!(receipt["credential"], "issued-admin-token");
    let recorded = hub.all().pop().expect("recorded request");
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/admin/credentials");
    assert_eq!(recorded.body["tier"], "owner");
    assert_eq!(recorded.body["label"], "ci bot");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer stored-admin-token")
    );
}

#[tokio::test]
async fn create_credential_local_sends_tier_and_label_and_prints_a_login_command() {
    let url = "http://127.0.0.1:1";
    let home = short_worker_home("worker-bearer", url);
    let reply = json!({
        "operation": "credential_issue",
        "ok": true,
        "message": "issued",
        "adminCredential": {
            "credentialId": "adm_local",
            "credential": "adm_local.secret",
            "tier": "readonly",
            "label": "monitor",
        },
    });
    let server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) = run_with_home(
        &[
            "create",
            "credential",
            "--tier",
            "readonly",
            "--label",
            "monitor",
            "--local",
        ],
        url,
        None,
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let request: Value = serde_json::from_str(&server.join().unwrap()).unwrap();
    assert_eq!(request["operation"], "credential_issue");
    assert_eq!(request["tier"], "readonly");
    assert_eq!(request["label"], "monitor");
    assert!(out.contains("Tier:          readonly"), "{out}");
    assert!(out.contains("adm_local.secret"), "{out}");
    assert!(out.contains("myrlet login"), "{out}");
}

#[tokio::test]
async fn list_credentials_human_output_shows_tier_and_label() {
    let url = "http://127.0.0.1:1";
    let home = short_worker_home("worker-bearer", url);
    let reply = json!({
        "operation": "credentials_list",
        "ok": true,
        "message": "admin credentials",
        "credentials": [{
            "credentialId": "adm_1",
            "tier": "owner",
            "label": "ci bot",
            "createdAtMs": 1,
        }],
    });
    let server = serve_one_local_admin_request(home.path(), reply);
    let (code, out, err) =
        run_with_home(&["list", "credentials", "--local"], url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let _request = server.join().unwrap();
    assert!(out.contains("adm_1"), "{out}");
    assert!(out.contains("owner"), "{out}");
    assert!(out.contains("ci bot"), "{out}");
}

#[tokio::test]
async fn login_infers_the_credential_id_from_a_self_identifying_token() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let (code, _out, err) = run_with_home_stdin(
        &["--json", "login"],
        &url,
        home.path(),
        "adm_1.issued-secret\n",
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let stored = protocol::load_admin_credentials(&home.path().join("credentials.json")).unwrap();
    assert_eq!(stored.credential_id, "adm_1");
    assert_eq!(stored.token, "adm_1.issued-secret");
    assert_eq!(stored.tier, Some(protocol::ApiCredentialTier::Admin));
}

#[tokio::test]
async fn whoami_reports_a_stored_credential_tier_without_printing_the_secret() {
    let url = "https://hub.example";
    let home = short_worker_home("worker-bearer", url);
    protocol::save_admin_credentials(
        &home.path().join("credentials.json"),
        &protocol::AdminCredentials {
            hub_origin: url.to_string(),
            credential_id: "adm_ro".to_string(),
            tier: Some(protocol::ApiCredentialTier::Readonly),
            token: "super-secret-readonly-token".to_string(),
        },
    )
    .unwrap();
    let (code, out, err) = run_with_home(&["--json", "whoami"], url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["tier"], "readonly", "{out}");
    assert!(!out.contains("super-secret-readonly-token"));
    let (code, out, err) = run_with_home(&["whoami"], url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("Tier:          readonly"), "{out}");
    assert!(!out.contains("super-secret-readonly-token"));
}

#[tokio::test]
async fn login_validates_scoped_owner_and_readonly_api_tokens_without_the_admin_list() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    for (token, expected_id, expected_tier) in [
        ("adm_owner.owner-api-secret", "adm_owner", "owner"),
        ("adm_ro.readonly-api-secret", "adm_ro", "readonly"),
    ] {
        let home = short_worker_home("worker-bearer", &url);
        let (code, out, err) = run_with_home_stdin(
            &["--json", "login"],
            &url,
            home.path(),
            &format!("{token}\n"),
        )
        .await;
        assert_eq!(code, ExitCode::SUCCESS, "{err}");
        let receipt: Value = serde_json::from_str(out.trim()).expect("JSON receipt");
        assert_eq!(receipt["credentialId"], expected_id);
        assert_eq!(receipt["tier"], expected_tier);
        let stored =
            protocol::load_admin_credentials(&home.path().join("credentials.json")).unwrap();
        assert_eq!(stored.credential_id, expected_id);
        assert_eq!(
            stored.tier,
            Some(protocol::ApiCredentialTier::parse(expected_tier).unwrap())
        );
        assert_eq!(stored.token, token);
        assert!(!out.contains(token) && !err.contains(token));
    }
}

#[tokio::test]
async fn login_stores_the_qualified_bearer_when_the_bare_secret_was_rejected() {
    let url = start(Hub::default()).await;
    let home = short_worker_home("worker-bearer", &url);
    let (code, out, err) = run_with_home_stdin(
        &["--json", "login", "--credential-id", "adm_owner"],
        &url,
        home.path(),
        "owner-api-secret\n",
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS);
    let stored = protocol::load_admin_credentials(&home.path().join("credentials.json")).unwrap();
    assert_eq!(stored.token, "adm_owner.owner-api-secret");
    assert!(!out.contains("owner-api-secret") && !err.contains("owner-api-secret"));
}

#[tokio::test]
async fn login_rejects_an_owner_tier_worker_token_even_with_a_credential_id() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let (code, _out, err) = run_with_home_stdin(
        &["--json", "login", "--credential-id", "adm_worker"],
        &url,
        home.path(),
        "owner-worker-secret\n",
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(
        !home.path().join("credentials.json").exists(),
        "a Worker credential must never be stored as a CLI/API credential"
    );
}

#[tokio::test]
async fn enroll_auto_approve_forwards_the_single_use_flag() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (json, _) = ok(
        &[
            "--json",
            "enroll",
            "--ttl-seconds",
            "600",
            "--suggested-worker-id",
            "0000000000000000",
            "--auto-approve",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&json).unwrap();
    assert_eq!(value["autoApprove"], true);
    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/enrollment-codes");
    assert_eq!(request.body["autoApprove"], true);
    assert_eq!(request.body["suggestedWorkerId"], "0000000000000000");

    let (human, _) = ok(&["enroll"], &url).await;
    assert!(human.contains("AutoApprove: false"), "{human}");
    let request = hub.all().pop().unwrap();
    assert_eq!(request.body["autoApprove"], false);
}

/// Run the in-process CLI with an explicit environment and injected stdin.
async fn run_with_env_and_stdin(
    args: &[&str],
    env: &[(&str, &str)],
    stdin: &str,
) -> (ExitCode, String, String) {
    let env: std::collections::HashMap<String, String> = env
        .iter()
        .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
        .collect();
    let args: Vec<String> = args.iter().map(|arg| arg.to_string()).collect();
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = myrlet::run_with_io_with_stdin(
        &args,
        |key| env.get(key).cloned(),
        stdin,
        &mut stdout,
        &mut stderr,
    )
    .await;
    (
        code,
        String::from_utf8(stdout).unwrap(),
        String::from_utf8(stderr).unwrap(),
    )
}

#[tokio::test]
async fn operator_commands_default_myrlet_home_to_xdg_then_home() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let xdg = private_tempdir();
    let xdg_home = xdg.path().join("myrlet");
    protocol::ensure_private_dir(&xdg_home).unwrap();
    save_admin(&xdg_home, &url, "adm_xdg");
    let stored_token = protocol::load_admin_credentials(&xdg_home.join("credentials.json"))
        .unwrap()
        .token;

    // The stored hubOrigin is the default Hub URL when MYRLET_HUB_URL is unset.
    let (code, _out, err) = run_with_env(
        &["list", "tasks"],
        &[("XDG_CONFIG_HOME", xdg.path().to_str().unwrap())],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.path, "/v1/tasks");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some(format!("Bearer {stored_token}").as_str())
    );

    // Without XDG_CONFIG_HOME, the default is $HOME/.config/myrlet.
    let user_home = private_tempdir();
    let config_dir = user_home.path().join(".config");
    let home_home = config_dir.join("myrlet");
    protocol::ensure_private_dir(&config_dir).unwrap();
    protocol::ensure_private_dir(&home_home).unwrap();
    save_admin(&home_home, &url, "adm_home");
    let (code, out, err) = run_with_env(
        &["--json", "whoami"],
        &[("HOME", user_home.path().to_str().unwrap())],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialSource"], "credentials.json");
    assert_eq!(status["credentialId"], "adm_home");

    // XDG_CONFIG_HOME takes precedence over HOME.
    let (code, out, err) = run_with_env(
        &["--json", "whoami"],
        &[
            ("XDG_CONFIG_HOME", xdg.path().to_str().unwrap()),
            ("HOME", user_home.path().to_str().unwrap()),
        ],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialId"], "adm_xdg");
}

#[tokio::test]
async fn local_and_worker_setup_commands_still_require_explicit_myrlet_home() {
    let xdg = private_tempdir();
    let user_home = private_tempdir();
    let env = [
        ("XDG_CONFIG_HOME", xdg.path().to_str().unwrap()),
        ("HOME", user_home.path().to_str().unwrap()),
    ];
    for args in [
        vec!["check", "config"],
        vec!["show", "worker-config"],
        vec!["update", "worker-config", "--slots", "0"],
        vec!["pair"],
        vec!["list", "credentials", "--local"],
        vec!["create", "credential", "--local"],
    ] {
        let (code, _, err) = run_with_env(&args, &env).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("MYRLET_HOME"), "{args:?}: {err}");
    }
}

#[tokio::test]
async fn login_hub_url_overrides_env_and_creates_default_homes() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    for (env_key, expected_home) in [("XDG_CONFIG_HOME", "myrlet"), ("HOME", ".config/myrlet")] {
        let root = private_tempdir();
        let (code, out, err) = run_with_env_and_stdin(
            &["--json", "login", "--hub-url", &url],
            &[
                (env_key, root.path().to_str().unwrap()),
                ("MYRLET_HUB_URL", "http://127.0.0.1:1"),
            ],
            "adm_1.issued-secret\n",
        )
        .await;
        assert_eq!(code, ExitCode::SUCCESS, "{env_key}: {err}");
        let receipt: Value = serde_json::from_str(out.trim()).unwrap();
        assert_eq!(receipt["hubOrigin"], url);
        assert_eq!(receipt["credentialId"], "adm_1");
        assert!(!out.contains("issued-secret"));
        let home = root.path().join(expected_home);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&home).unwrap().permissions().mode() & 0o777,
                0o700
            );
            assert_eq!(
                std::fs::metadata(home.join("credentials.json"))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777,
                0o600
            );
        }
        let stored = protocol::load_admin_credentials(&home.join("credentials.json")).unwrap();
        assert_eq!(stored.hub_origin, url);
        assert_eq!(stored.credential_id, "adm_1");
        assert_eq!(stored.token, "adm_1.issued-secret");
    }
}

#[tokio::test]
async fn login_fails_closed_on_unsafe_roots_and_keeps_existing_credentials() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // A symlinked root is refused and never written through.
    let target = private_tempdir();
    let links = private_tempdir();
    let link = links.path().join("home");
    std::os::unix::fs::symlink(target.path(), &link).unwrap();
    let (code, _, err) = run_with_env_and_stdin(
        &["login", "--hub-url", &url],
        &[("MYRLET_HOME", link.to_str().unwrap())],
        "adm_1.secret\n",
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("symlink"), "{err}");
    assert!(!target.path().join("credentials.json").exists());

    // Parent traversal is refused.
    let traversal = format!("{}/../outside", target.path().display());
    let (code, _, err) = run_with_env_and_stdin(
        &["login", "--hub-url", &url],
        &[("MYRLET_HOME", traversal.as_str())],
        "adm_1.secret\n",
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains(".."), "{err}");

    // A root inside a Git checkout is refused.
    let repo = private_tempdir();
    std::fs::create_dir(repo.path().join(".git")).unwrap();
    let git_home = repo.path().join("home");
    let (code, _, err) = run_with_env_and_stdin(
        &["login", "--hub-url", &url],
        &[("MYRLET_HOME", git_home.to_str().unwrap())],
        "adm_1.secret\n",
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("Git repository"), "{err}");
    assert!(!git_home.exists());

    // A permissive existing credential file fails closed without replacing it.
    let home = private_tempdir();
    save_admin(home.path(), &url, "adm_old");
    let credentials = home.path().join("credentials.json");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&credentials, std::fs::Permissions::from_mode(0o644)).unwrap();
    }
    let (code, _, err) = run_with_env_and_stdin(
        &["login", "--hub-url", &url],
        &[("MYRLET_HOME", home.path().to_str().unwrap())],
        "adm_new.secret\n",
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("accessible by group or others"), "{err}");
}

#[tokio::test]
async fn env_sources_override_stored_credentials_and_empty_values_fall_through() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_credential(
        home.path(),
        "https://stored.example",
        "adm_stored",
        "stored-admin-secret",
    );

    // MYRLET_ADMIN_TOKEN wins over a stored credential bound to a different origin.
    let (code, _, err) = run_with_home_env(
        &["list", "tasks"],
        &url,
        home.path(),
        &[("MYRLET_ADMIN_TOKEN", "override-admin-secret")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer override-admin-secret")
    );

    // The env token also wins when the stored root file is unsafe to read.
    let unsafe_home = short_worker_home("worker-bearer", &url);
    save_credential(
        unsafe_home.path(),
        "https://stored.example",
        "adm_stored",
        "stored-admin-secret",
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            unsafe_home.path().join("credentials.json"),
            std::fs::Permissions::from_mode(0o644),
        )
        .unwrap();
    }
    let (code, _, err) = run_with_home_env(
        &["list", "tasks"],
        &url,
        unsafe_home.path(),
        &[("MYRLET_ADMIN_TOKEN", "override-admin-secret")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer override-admin-secret")
    );

    // Empty or blank env values count as unset, so the stored credential and hubOrigin apply.
    let fallback_home = short_worker_home("worker-bearer", &url);
    save_credential(
        fallback_home.path(),
        &url,
        "adm_stored",
        "stored-admin-secret",
    );
    for extras in [
        vec![
            ("MYRLET_HUB_URL", ""),
            ("MYRLET_ADMIN_TOKEN", ""),
            ("MYRLET_CREDENTIAL_MODE", ""),
        ],
        vec![("MYRLET_HUB_URL", "   ")],
    ] {
        let (code, _, err) =
            run_with_home_env(&["list", "tasks"], &url, fallback_home.path(), &extras).await;
        assert_eq!(code, ExitCode::SUCCESS, "{extras:?}: {err}");
        let recorded = hub.all().pop().unwrap();
        assert_eq!(
            recorded.authorization.as_deref(),
            Some("Bearer stored-admin-secret"),
            "{extras:?}"
        );
    }
}

#[tokio::test]
async fn configured_hub_url_overrides_stored_origin_and_mismatch_omits_the_token() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    save_credential(
        home.path(),
        "https://stored.example",
        "adm_stored",
        "stored-secret-token",
    );

    // The configured origin wins over the stored hubOrigin and refuses a foreign binding.
    let (code, out, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(out.is_empty(), "{out}");
    assert!(err.contains("bound to https://stored.example"), "{err}");
    assert!(err.contains(&url), "{err}");
    assert!(!err.contains("stored-secret-token"), "{err}");
    assert!(hub.all().is_empty(), "{:?}", hub.all());
}

#[tokio::test]
async fn stored_origin_matches_canonically_without_forwarding_to_a_path() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let port = url.rsplit(':').next().unwrap();
    save_credential(
        home.path(),
        &format!("HTTP://127.0.0.1:{port}/ignored/path?q=1#fragment"),
        "adm_canonical",
        "canonical-secret-token",
    );

    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.path, "/v1/tasks");
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer canonical-secret-token")
    );
}

#[cfg(unix)]
#[tokio::test]
async fn unsafe_credential_files_fail_closed_without_sending_or_leaking_either_token() {
    use std::os::unix::fs::PermissionsExt;

    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // A permissive root file falls back to the Worker file only when that file is safe.
    let home = short_worker_home("worker-secret-token", &url);
    save_credential(home.path(), &url, "adm_stored", "stored-admin-secret");
    std::fs::set_permissions(
        home.path().join("credentials.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    std::fs::set_permissions(
        home.path().join("worker/credentials.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let (code, out, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("accessible by group or others"), "{err}");
    assert!(err.contains("mode 644"), "{err}");
    for secret in ["stored-admin-secret", "worker-secret-token"] {
        assert!(
            !out.contains(secret) && !err.contains(secret),
            "{secret}: {err}"
        );
    }
    assert!(hub.all().is_empty());

    // Worker mode rejects a permissive Worker file even when an Admin source is present.
    let worker_home = short_worker_home("worker-secret-token", &url);
    save_credential(
        worker_home.path(),
        &url,
        "adm_stored",
        "stored-admin-secret",
    );
    std::fs::set_permissions(
        worker_home.path().join("worker/credentials.json"),
        std::fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let (code, out, err) = run_with_home_env(
        &["list", "tasks"],
        &url,
        worker_home.path(),
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_ADMIN_TOKEN", "admin-override-secret"),
        ],
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("MYRLET_CREDENTIAL_MODE=worker"), "{err}");
    assert!(err.contains("mode 644"), "{err}");
    for secret in [
        "stored-admin-secret",
        "admin-override-secret",
        "worker-secret-token",
    ] {
        assert!(
            !out.contains(secret) && !err.contains(secret),
            "{secret}: {err}"
        );
    }
    assert!(hub.all().is_empty());
}

#[cfg(unix)]
#[tokio::test]
async fn symlinked_admin_credential_is_unreadable_for_commands_but_not_for_worker_fallback() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let target_dir = private_tempdir();
    let target = target_dir.path().join("admin.json");
    // Write the real private target outside the home and link credentials.json to it.
    protocol::save_admin_credentials(
        &target,
        &protocol::AdminCredentials {
            hub_origin: url.clone(),
            credential_id: "adm_linked".to_string(),
            tier: None,
            token: "linked-admin-secret".to_string(),
        },
    )
    .unwrap();
    std::os::unix::fs::symlink(&target, home.path().join("credentials.json")).unwrap();

    let (code, _, err) = run_with_home(&["list", "tasks"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(
        recorded.authorization.as_deref(),
        Some("Bearer worker-bearer")
    );

    let (code, out, err) = run_with_home(&["enroll"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("Admin credential"), "{err}");
    assert!(!out.contains("linked-admin-secret") && !err.contains("linked-admin-secret"));
    assert_eq!(
        hub.all().len(),
        1,
        "only the Worker command reached the Hub"
    );
}

#[tokio::test]
async fn explicit_myrlet_home_overrides_xdg_and_home_defaults() {
    let url = "https://hub.example";
    let explicit = private_tempdir();
    let xdg_root = private_tempdir();
    let xdg_home = xdg_root.path().join("myrlet");
    let user_home = private_tempdir();
    let config_dir = user_home.path().join(".config");
    let dot_home = config_dir.join("myrlet");
    protocol::ensure_private_dir(&xdg_home).unwrap();
    protocol::ensure_private_dir(&config_dir).unwrap();
    protocol::ensure_private_dir(&dot_home).unwrap();
    save_credential(explicit.path(), url, "adm_explicit", "explicit-token");
    save_credential(&xdg_home, url, "adm_xdg", "xdg-token");
    save_credential(&dot_home, url, "adm_dot", "dot-token");

    let env = [
        ("MYRLET_HUB_URL", url),
        ("MYRLET_HOME", explicit.path().to_str().unwrap()),
        ("XDG_CONFIG_HOME", xdg_root.path().to_str().unwrap()),
        ("HOME", user_home.path().to_str().unwrap()),
    ];
    let (code, out, err) = run_with_env(&["--json", "whoami"], &env).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialId"], "adm_explicit");
    assert!(!out.contains("explicit-token"));

    // An explicitly blank MYRLET_HOME falls back to XDG_CONFIG_HOME, then HOME.
    let (code, out, err) = run_with_env(
        &["--json", "whoami"],
        &[
            ("MYRLET_HUB_URL", url),
            ("MYRLET_HOME", ""),
            ("XDG_CONFIG_HOME", xdg_root.path().to_str().unwrap()),
            ("HOME", user_home.path().to_str().unwrap()),
        ],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialId"], "adm_xdg");

    // Without XDG_CONFIG_HOME, a blank explicit override falls back to HOME.
    let (code, out, err) = run_with_env(
        &["--json", "whoami"],
        &[
            ("MYRLET_HUB_URL", url),
            ("MYRLET_HOME", ""),
            ("XDG_CONFIG_HOME", ""),
            ("HOME", user_home.path().to_str().unwrap()),
        ],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let status: Value = serde_json::from_str(&out).unwrap();
    assert_eq!(status["credentialId"], "adm_dot");
}

fn save_credential(home: &std::path::Path, hub_origin: &str, id: &str, token: &str) {
    protocol::save_admin_credentials(
        &home.join("credentials.json"),
        &protocol::AdminCredentials {
            hub_origin: hub_origin.to_string(),
            credential_id: id.to_string(),
            tier: None,
            token: token.to_string(),
        },
    )
    .unwrap();
}
