use super::*;

#[tokio::test]
async fn doctor_overlaps_remote_probes_even_when_stats_denies_access() {
    for (reply, status) in [
        (StatsReply::Unauthorized, "fail"),
        (StatsReply::Forbidden, "ok"),
    ] {
        let mut config = StubConfig::healthy(Some(http_date_now()), reply);
        config.probe_barrier = Some(Arc::new(tokio::sync::Barrier::new(3)));
        let (url, _) = start_stub(config).await;
        let home = TestHome::new();
        home.worker_credential("worker-bearer-secret", &url);
        let report =
            tokio::time::timeout(std::time::Duration::from_secs(5), home.json_report(&url))
                .await
                .expect("all three probes must start before any responds");
        assert_eq!(check(&report, "auth")["status"], status);
        assert_eq!(check(&report, "hub")["status"], "ok");
        assert_eq!(check(&report, "remote-mcp-oauth")["status"], "skipped");
        assert!(!report.to_string().contains("worker-bearer-secret"));
    }
}

#[tokio::test]
async fn doctor_json_reports_every_check_and_never_echoes_secrets() {
    let (url, seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-bearer-secret", &url);
    let executor = home.executable("acp-test", 0o755);
    home.worker_config(&acp_config(&executor));

    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(err.is_empty(), "{err}");
    assert!(!out.contains("Onboarding:"), "{out}");

    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "ok", "{report}");
    assert_eq!(report["hubUrl"], url);
    let ids: Vec<&str> = report["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|check| check["id"].as_str().unwrap())
        .collect();
    assert_eq!(
        ids,
        [
            "auth",
            "hub",
            "clock",
            "worker-config",
            "home-permissions",
            "local-data",
            "remote-mcp-oauth",
        ]
    );
    for check_id in ["auth", "hub", "clock", "worker-config", "home-permissions"] {
        assert_eq!(check(&report, check_id)["status"], "ok", "{check_id}");
    }
    assert_eq!(check(&report, "local-data")["status"], "skipped");
    let remote_mcp = check(&report, "remote-mcp-oauth");
    assert_eq!(remote_mcp["status"], "skipped", "{remote_mcp}");
    assert_eq!(
        remote_mcp["detail"],
        "Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)"
    );
    assert_eq!(
        remote_mcp["data"]["protectedResourceStatus"], 404,
        "{remote_mcp}"
    );

    let auth = check(&report, "auth");
    assert_eq!(auth["data"]["source"], "worker/credentials.json");
    assert_eq!(auth["data"]["hubOrigin"], url);
    assert_eq!(auth["data"]["credentialKind"], "worker");
    assert_eq!(auth["data"]["workerId"], "0000000000000000");
    assert_eq!(auth["data"]["permissionTier"], "worker");
    assert_eq!(auth["data"]["valid"], true);
    assert!(auth["data"].get("credentialId").is_none(), "{auth}");

    let hub = check(&report, "hub");
    assert!(hub["data"]["latencyMs"].as_u64().is_some(), "{hub}");
    let clock = check(&report, "clock");
    assert!(clock["data"]["skewMs"].as_i64().is_some(), "{clock}");
    assert_eq!(clock["data"]["toleranceMs"], 60_000);

    let config = check(&report, "worker-config");
    assert_eq!(config["data"]["present"], true);
    let executors = config["data"]["executors"].as_array().unwrap();
    assert_eq!(executors.len(), 1, "{config}");
    assert_eq!(executors[0]["kind"], "acp");
    assert_eq!(executors[0]["name"], "test-acp");
    assert_eq!(executors[0]["executable"], executor.display().to_string());
    assert_eq!(executors[0]["status"], "ok");

    let permissions = check(&report, "home-permissions");
    let entries = permissions["data"]["entries"].as_array().unwrap();
    assert!(entries.len() >= 5, "{permissions}");
    for entry in entries {
        assert_eq!(entry["status"], "ok", "{entry}");
        assert!(entry["expectedMode"].is_string(), "{entry}");
    }
    let root = entries
        .iter()
        .find(|entry| entry["path"] == home.path().display().to_string())
        .unwrap();
    assert_eq!(root["mode"], "0700");
    let worker_credentials = entries
        .iter()
        .find(|entry| {
            entry["path"]
                .as_str()
                .unwrap()
                .ends_with("worker/credentials.json")
        })
        .unwrap();
    assert_eq!(worker_credentials["mode"], "0600");

    let requests = seen.requests();
    let health_requests: Vec<_> = requests
        .iter()
        .filter(|request| request.path == "/v1/health")
        .collect();
    assert_eq!(health_requests.len(), 1);
    assert_eq!(health_requests[0].authorization, None);
    assert_eq!(
        seen.stats_authorizations(),
        [Some("Bearer worker-bearer-secret".to_string())]
    );

    assert_no_secret(&[&out, &err], &["worker-bearer-secret"]);
}

#[tokio::test]
async fn doctor_human_output_is_a_compact_checklist_without_secrets() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-bearer-secret", &url);
    let executor = home.executable("acp-test", 0o755);
    home.worker_config(&acp_config(&executor));

    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(err.is_empty(), "{err}");
    assert!(out.contains("myrlet doctor"), "{out}");
    assert!(out.contains(&format!("Hub: {url}")), "{out}");
    for check_id in ["auth", "hub", "clock", "worker-config", "home-permissions"] {
        assert!(
            out.contains(&format!("[OK] {check_id}")),
            "{check_id}: {out}"
        );
    }
    assert!(
        out.contains("[SKIP] local-data"),
        "local-data should skip cleanly without data: {out}"
    );
    assert!(
        out.contains("[SKIP] remote-mcp-oauth")
            && out.contains("Remote MCP OAuth metadata unavailable (Remote MCP or OAuth disabled)"),
        "{out}"
    );
    assert!(
        out.contains("Status: ok (5 ok, 0 warn, 0 fail, 2 skipped)"),
        "{out}"
    );
    assert!(
        out.lines()
            .last()
            .is_some_and(|line| line.starts_with("Onboarding:") && line.contains("prompt:hub")),
        "{out}"
    );
    assert_no_secret(&[&out, &err], &["worker-bearer-secret"]);
}

#[tokio::test]
async fn doctor_warns_on_clock_skew_and_a_missing_date_header() {
    let (skewed_url, _) = start_stub(StubConfig::healthy(
        Some("Sun, 06 Nov 1994 08:49:37 GMT".to_string()),
        StatsReply::Ok,
    ))
    .await;
    let (code, out, err) = run(
        &["--json", "doctor"],
        Some(&skewed_url),
        Some("admin-secret"),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    let clock = check(&report, "clock");
    assert_eq!(clock["status"], "warn");
    assert!(
        clock["data"]["skewMs"].as_i64().unwrap() > 60_000,
        "{clock}"
    );
    assert_eq!(clock["data"]["toleranceMs"], 60_000);

    let no_date_url = start_bare_health().await;
    let (code, out, err) = run(&["--json", "doctor"], Some(&no_date_url), None).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    let clock = check(&report, "clock");
    assert_eq!(clock["status"], "warn");
    assert!(clock["data"].get("skewMs").is_none(), "{clock}");
    assert!(clock["detail"].as_str().unwrap().contains("Date header"));
    assert_eq!(report["status"], "warn");
}

#[tokio::test]
async fn doctor_reports_a_partial_remote_failure_without_hiding_other_checks() {
    let (url, _) = start_stub(
        StubConfig::healthy(Some(http_date_now()), StatsReply::Forbidden)
            .with_oauth(OAuthMetadataReply::Status(503)),
    )
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-partial-failure-secret", &url);
    let executor = home.executable("acp-test", 0o755);
    home.worker_config(&acp_config(&executor));

    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(err.is_empty(), "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["status"], "fail", "{report}");
    for check_id in ["auth", "hub", "clock", "worker-config", "home-permissions"] {
        assert_eq!(
            check(&report, check_id)["status"],
            "ok",
            "{check_id}: {report}"
        );
    }
    assert_eq!(check(&report, "local-data")["status"], "skipped");
    let remote = check(&report, "remote-mcp-oauth");
    assert_eq!(remote["status"], "fail", "{remote}");
    assert_eq!(remote["data"]["protectedResourceStatus"], 503, "{remote}");
    assert!(
        remote["detail"]
            .as_str()
            .unwrap()
            .contains("metadata returned HTTP 503"),
        "{remote}"
    );
    assert_no_secret(&[&out, &err], &["worker-partial-failure-secret"]);

    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(err.is_empty(), "{err}");
    assert!(out.contains("[OK] auth"), "{out}");
    assert!(out.contains("[OK] hub"), "{out}");
    assert!(out.contains("[FAIL] remote-mcp-oauth"), "{out}");
    assert!(
        out.contains("Status: fail (5 ok, 0 warn, 1 fail, 1 skipped)"),
        "{out}"
    );
    assert_no_secret(&[&out, &err], &["worker-partial-failure-secret"]);
}
