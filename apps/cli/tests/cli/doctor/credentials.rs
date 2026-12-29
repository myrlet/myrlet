use super::*;

#[tokio::test]
async fn doctor_validates_admin_token_admin_file_and_owner_tier() {
    let (url, seen) = start_stub(StubConfig::healthy(Some(http_date_now()), StatsReply::Ok)).await;

    // An explicit Admin override needs no MYRLET_HOME.
    let (code, out, err) = run(
        &["--json", "doctor"],
        Some(&url),
        Some("admin-secret-token"),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    // This Hub serves stats but no credential list. Stats alone cannot prove admin tier.
    assert_eq!(report["status"], "warn", "{report}");
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "warn");
    assert_eq!(auth["data"]["source"], "MYRLET_ADMIN_TOKEN");
    assert_eq!(auth["data"]["credentialKind"], "admin");
    assert!(auth["data"].get("permissionTier").is_none());
    assert_eq!(auth["data"]["valid"], true);
    assert!(auth["data"].get("credentialId").is_none(), "{auth}");
    assert_no_secret(&[&out, &err], &["admin-secret-token"]);

    // A stored root-level Admin credential takes precedence over the Worker credential.
    let home = TestHome::new();
    home.worker_credential("worker-fallback-secret", &url);
    home.admin_credential(
        "adm_0123456789abcdef0123456789abcdef",
        "admin-file-secret",
        &url,
    );
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let auth = check(&report, "auth");
    assert_eq!(auth["data"]["source"], "credentials.json");
    assert_eq!(
        auth["data"]["credentialId"],
        "adm_0123456789abcdef0123456789abcdef"
    );
    assert_eq!(auth["data"]["permissionTier"], "admin");
    assert_eq!(auth["data"]["valid"], true);
    assert_eq!(
        seen.stats_authorizations().last(),
        Some(&Some("Bearer admin-file-secret".to_string()))
    );
    assert_no_secret(
        &[&out, &err],
        &["worker-fallback-secret", "admin-file-secret"],
    );

    // A Worker credential that passes the Owner-gated stats probe reports owner tier.
    let (owner_url, owner_seen) =
        start_stub(StubConfig::healthy(Some(http_date_now()), StatsReply::Ok)).await;
    let owner_home = TestHome::new();
    owner_home.worker_credential("worker-owner-secret", &owner_url);
    let (code, out, err) = run_with_home_env(
        &["--json", "doctor"],
        &owner_url,
        owner_home.path(),
        &[("MYRLET_CREDENTIAL_MODE", "worker")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let auth = check(&report, "auth");
    assert_eq!(auth["data"]["source"], "worker/credentials.json");
    assert_eq!(auth["data"]["credentialKind"], "worker");
    assert_eq!(auth["data"]["permissionTier"], "owner");
    assert_eq!(auth["data"]["valid"], true);
    assert_eq!(
        owner_seen.stats_authorizations(),
        [Some("Bearer worker-owner-secret".to_string())]
    );
    assert_no_secret(&[&out, &err], &["worker-owner-secret"]);
}

#[tokio::test]
async fn doctor_reports_a_scoped_readonly_credential_tier() {
    let (url, _seen) = start_stub(StubConfig::healthy(Some(http_date_now()), StatsReply::Ok)).await;
    let home = TestHome::new();
    protocol::save_admin_credentials(
        &home.home.admin_credentials(),
        &AdminCredentials {
            hub_origin: protocol::canonical_origin(&url).unwrap(),
            credential_id: "adm_ro_doctor".to_string(),
            tier: Some(protocol::ApiCredentialTier::Readonly),
            token: "readonly-secret-token".to_string(),
        },
    )
    .unwrap();
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let auth = check(&report, "auth");
    assert_eq!(auth["data"]["permissionTier"], "readonly", "{auth}");
    assert_eq!(auth["data"]["valid"], true, "{auth}");
    assert!(!out.contains("readonly-secret-token"));
}

#[tokio::test]
async fn doctor_fails_closed_on_revoked_or_missing_worker_credentials() {
    // Worker mode never falls back to MYRLET_ADMIN_TOKEN.
    let (url, seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Unauthorized,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("revoked-worker-secret", &url);
    let (code, out, err) = run_with_home_env(
        &["--json", "doctor"],
        &url,
        home.path(),
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_ADMIN_TOKEN", "ignored-admin-secret"),
        ],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["status"], "fail", "{report}");
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "fail");
    assert_eq!(auth["data"]["source"], "worker/credentials.json");
    assert_eq!(auth["data"]["credentialKind"], "worker");
    assert_eq!(auth["data"]["valid"], false);
    assert!(auth["data"].get("permissionTier").is_none(), "{auth}");
    assert_eq!(
        seen.stats_authorizations(),
        [Some("Bearer revoked-worker-secret".to_string())]
    );
    assert_no_secret(
        &[&out, &err],
        &["revoked-worker-secret", "ignored-admin-secret"],
    );

    // A missing Worker credential fails before any authenticated probe.
    let (missing_url, missing_seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Unauthorized,
    ))
    .await;
    let missing_home = TestHome::new();
    let (code, out, err) = run_with_home_env(
        &["--json", "doctor"],
        &missing_url,
        missing_home.path(),
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_ADMIN_TOKEN", "ignored-admin-secret"),
        ],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["status"], "fail", "{report}");
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "fail");
    assert_eq!(auth["data"]["source"], "worker/credentials.json");
    assert!(auth["data"].get("valid").is_none(), "{auth}");
    assert!(missing_seen.stats_authorizations().is_empty());
    let permissions = check(&report, "home-permissions");
    assert!(
        permissions["data"]["entries"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| {
                !entry["path"]
                    .as_str()
                    .unwrap()
                    .ends_with("credentials.json")
            }),
        "missing credential file must be omitted: {permissions}"
    );
    assert_no_secret(
        &[&out, &err],
        &["revoked-worker-secret", "ignored-admin-secret"],
    );
}

#[tokio::test]
async fn doctor_requires_confirmed_worker_tier_for_forbidden_responses() {
    for reply in [
        StatsReply::ForbiddenMissingTier,
        StatsReply::ForbiddenUnexpectedTier,
    ] {
        let (url, _) = start_stub(StubConfig::healthy(Some(http_date_now()), reply)).await;
        let home = TestHome::new();
        home.worker_credential("worker-unconfirmed-secret", &url);
        let (code, out, err) = run_with_home_env(
            &["--json", "doctor"],
            &url,
            home.path(),
            &[("MYRLET_CREDENTIAL_MODE", "worker")],
        )
        .await;
        assert_eq!(code, ExitCode::SUCCESS, "{err}");
        let report = parse_json(&out);
        let auth = check(&report, "auth");
        assert_eq!(auth["status"], "warn", "{auth}");
        assert!(auth["data"].get("permissionTier").is_none(), "{auth}");
        assert!(auth["data"].get("valid").is_none(), "{auth}");
        assert_no_secret(&[&out, &err], &["worker-unconfirmed-secret"]);
    }

    // An Admin credential receiving 403 is not mislabeled as a Worker credential.
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let (code, out, err) = run(
        &["--json", "doctor"],
        Some(&url),
        Some("admin-forbidden-secret"),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "warn", "{auth}");
    assert_eq!(auth["data"]["credentialKind"], "admin");
    assert!(auth["data"].get("permissionTier").is_none(), "{auth}");
    assert!(auth["data"].get("valid").is_none(), "{auth}");
    assert_no_secret(&[&out, &err], &["admin-forbidden-secret"]);
}
