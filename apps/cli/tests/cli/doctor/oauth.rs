use super::*;

#[tokio::test]
async fn doctor_reports_remote_mcp_disabled_and_healthy_in_text_and_json() {
    // A 404 means OAuth metadata is unavailable and is reported as a clean skip.
    let (url, seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-mcp-secret", &url);
    let report = home.json_report(&url).await;
    let remote = check(&report, "remote-mcp-oauth");
    assert_eq!(remote["status"], "skipped", "{remote}");
    assert_eq!(
        remote["detail"],
        "Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)"
    );
    assert_eq!(remote["data"]["protectedResourceStatus"], 404);
    assert!(remote["data"].get("issuer").is_none(), "{remote}");
    assert!(remote["data"].get("jwksUri").is_none(), "{remote}");

    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(
        out.contains("[SKIP] remote-mcp-oauth")
            && out.contains("Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)"),
        "{out}"
    );
    assert_no_secret(&[&out, &err], &["worker-mcp-secret"]);
    let metadata_requests: Vec<_> = seen
        .requests()
        .into_iter()
        .filter(|request| request.path == "/.well-known/oauth-protected-resource")
        .collect();
    assert_eq!(metadata_requests.len(), 2, "{metadata_requests:?}");
    assert!(metadata_requests
        .iter()
        .all(|request| request.authorization.is_none()));

    // Healthy metadata advertises an issuer whose OIDC discovery supplies jwks_uri.
    let (healthy_url, healthy_seen) = start_stub(
        StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
            .with_oauth(OAuthMetadataReply::Healthy),
    )
    .await;
    let healthy_home = TestHome::new();
    healthy_home.worker_credential("worker-healthy-mcp-secret", &healthy_url);
    let (code, out, err) = run_with_home(
        &["--json", "doctor"],
        &healthy_url,
        None,
        healthy_home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "ok", "{report}");
    let remote = check(&report, "remote-mcp-oauth");
    assert_eq!(remote["status"], "ok", "{remote}");
    assert_eq!(remote["data"]["protectedResourceStatus"], 200);
    assert_eq!(remote["data"]["issuer"], format!("{healthy_url}/idp/"));
    assert_eq!(remote["data"]["discoveryStatus"], 200);
    assert_eq!(
        remote["data"]["jwksUri"],
        format!("{healthy_url}/idp/jwks.json")
    );
    assert!(
        remote["detail"].as_str().unwrap().contains("jwks_uri"),
        "{remote}"
    );

    let (code, out, err) =
        run_with_home(&["doctor"], &healthy_url, None, healthy_home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("[OK] remote-mcp-oauth"), "{out}");
    assert!(
        out.contains("Remote MCP OAuth metadata is reachable and OIDC discovery provides jwks_uri"),
        "{out}"
    );
    assert_no_secret(&[&out, &err], &["worker-healthy-mcp-secret"]);
    let requests = healthy_seen.requests();
    for path in [
        "/.well-known/oauth-protected-resource",
        "/idp/.well-known/openid-configuration",
    ] {
        let matching: Vec<_> = requests
            .iter()
            .filter(|request| request.path == path)
            .collect();
        assert_eq!(matching.len(), 2, "{path}: {requests:?}");
        assert!(matching
            .iter()
            .all(|request| request.authorization.is_none()));
    }
}

#[tokio::test]
async fn doctor_reports_discovery_issuer_failures_in_text_and_json() {
    let cases = vec![
        (
            "missing issuer",
            DiscoveryReply::Raw {
                status: 200,
                body: r#"{"jwks_uri":"https://id.example.test/keys.json"}"#.to_string(),
            },
            "issuer is missing",
        ),
        ("trailing slash only", DiscoveryReply::MissingTrailingSlash, "issuer does not match authorization_servers"),
        (
            "mismatched issuer",
            DiscoveryReply::Raw {
                status: 200,
                body: r#"{"issuer":"https://other.example.test/idp/","jwks_uri":"https://id.example.test/keys.json"}"#.to_string(),
            },
            "issuer does not match authorization_servers",
        ),
    ];

    for (name, discovery, expected) in cases {
        let (url, _) = start_stub(
            StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
                .with_oauth(OAuthMetadataReply::Healthy)
                .with_discovery(discovery),
        )
        .await;
        let home = TestHome::new();
        home.worker_credential("worker-issuer-failure-secret", &url);

        let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{name}: {err}");
        let report = parse_json(&out);
        assert_eq!(report["ok"], false, "{name}: {report}");
        let remote = check(&report, "remote-mcp-oauth");
        assert_eq!(remote["status"], "fail", "{name}: {remote}");
        assert_eq!(
            remote["data"]["issuer"],
            format!("{url}/idp/"),
            "{name}: {remote}"
        );
        assert!(
            remote["detail"].as_str().unwrap().contains(expected),
            "{name}: {remote}"
        );
        assert_no_secret(&[&out, &err], &["worker-issuer-failure-secret"]);

        let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{name}: {err}");
        assert!(out.contains("[FAIL] remote-mcp-oauth"), "{name}: {out}");
        assert!(out.contains(expected), "{name}: {out}");
        assert_no_secret(&[&out, &err], &["worker-issuer-failure-secret"]);
    }
}

#[tokio::test]
async fn doctor_fails_remote_mcp_oauth_for_misconfigured_or_unreachable_discovery() {
    let cases = vec![
        (
            "metadata status",
            OAuthMetadataReply::Status(503),
            DiscoveryReply::Healthy,
            "metadata returned HTTP 503",
        ),
        (
            "metadata invalid JSON",
            OAuthMetadataReply::Raw {
                status: 200,
                body: "not json".to_string(),
            },
            DiscoveryReply::Healthy,
            "not valid JSON",
        ),
        (
            "missing authorization_servers",
            OAuthMetadataReply::Raw {
                status: 200,
                body: "{}".to_string(),
            },
            DiscoveryReply::Healthy,
            "authorization_servers is missing",
        ),
        (
            "empty authorization_servers",
            OAuthMetadataReply::Raw {
                status: 200,
                body: r#"{"authorization_servers":[]}"#.to_string(),
            },
            DiscoveryReply::Healthy,
            "non-empty array",
        ),
        (
            "invalid issuer",
            OAuthMetadataReply::Raw {
                status: 200,
                body: r#"{"authorization_servers":["ftp://id.example.test"]}"#.to_string(),
            },
            DiscoveryReply::Healthy,
            "invalid HTTP(S) URL",
        ),
        (
            "unreachable issuer",
            OAuthMetadataReply::UnreachableIssuer,
            DiscoveryReply::Healthy,
            "issuer discovery failed",
        ),
        (
            "discovery status",
            OAuthMetadataReply::Healthy,
            DiscoveryReply::Status(503),
            "issuer discovery returned HTTP 503",
        ),
        (
            "discovery invalid JSON",
            OAuthMetadataReply::Healthy,
            DiscoveryReply::Raw {
                status: 200,
                body: "not json".to_string(),
            },
            "not valid JSON",
        ),
        (
            "missing jwks_uri",
            OAuthMetadataReply::Healthy,
            DiscoveryReply::MissingJwksUri,
            "jwks_uri is missing",
        ),
        (
            "invalid jwks_uri",
            OAuthMetadataReply::Healthy,
            DiscoveryReply::InvalidJwksUri,
            "jwks_uri is not an absolute HTTP(S) URL",
        ),
    ];

    for (name, oauth, discovery, expected) in cases {
        let (url, _) = start_stub(
            StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
                .with_oauth(oauth)
                .with_discovery(discovery),
        )
        .await;
        let home = TestHome::new();
        home.worker_credential("worker-oauth-failure-secret", &url);
        let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
        assert_eq!(code, ExitCode::SUCCESS, "{name}: {err}");
        let report = parse_json(&out);
        assert_eq!(report["ok"], false, "{name}: {report}");
        let remote = check(&report, "remote-mcp-oauth");
        assert_eq!(remote["status"], "fail", "{name}: {remote}");
        assert!(
            remote["detail"].as_str().unwrap().contains(expected),
            "{name}: {remote}"
        );
        assert_no_secret(&[&out, &err], &["worker-oauth-failure-secret"]);
    }

    let (url, _) = start_stub(
        StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
            .with_oauth(OAuthMetadataReply::Healthy)
            .with_discovery(DiscoveryReply::MissingJwksUri),
    )
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-oauth-text-secret", &url);
    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("[FAIL] remote-mcp-oauth"), "{out}");
    assert!(out.contains("jwks_uri is missing"), "{out}");
    assert_no_secret(&[&out, &err], &["worker-oauth-text-secret"]);
}
