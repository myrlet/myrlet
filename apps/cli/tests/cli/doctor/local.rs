use super::*;

#[tokio::test]
async fn doctor_skips_absent_worker_config_and_surfaces_config_failures() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-bearer-secret", &url);

    // No worker.yaml is not a failure for a CLI-only home.
    let report = home.json_report(&url).await;
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "ok", "{report}");
    let config = check(&report, "worker-config");
    assert_eq!(config["status"], "skipped");
    assert_eq!(config["data"]["present"], false);
    assert!(config["data"]["executors"].as_array().unwrap().is_empty());

    // Invalid YAML fails the worker-config check.
    home.worker_config("hub: [unterminated\n");
    let report = home.json_report(&url).await;
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["status"], "fail", "{report}");
    let config = check(&report, "worker-config");
    assert_eq!(config["status"], "fail");
    assert_eq!(config["data"]["present"], true);
    assert!(config["data"]["executors"].as_array().unwrap().is_empty());
    assert!(!config["detail"].as_str().unwrap().is_empty());

    // A valid config with a non-executable Executor fails that Executor and the check.
    let non_executable = home.executable("acp-nonexec", 0o644);
    home.worker_config(&acp_config(&non_executable));
    let report = home.json_report(&url).await;
    assert_eq!(report["status"], "fail", "{report}");
    let config = check(&report, "worker-config");
    assert_eq!(config["status"], "fail");
    let executors = config["data"]["executors"].as_array().unwrap();
    assert_eq!(executors.len(), 1, "{config}");
    assert_eq!(executors[0]["status"], "fail");
    assert_eq!(
        executors[0]["executable"],
        non_executable.display().to_string()
    );
    assert!(
        executors[0]["detail"]
            .as_str()
            .unwrap()
            .contains("not executable"),
        "{config}"
    );
}

#[tokio::test]
async fn doctor_checks_home_permissions_and_warns_on_a_shared_root() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-bearer-secret", &url);
    let executor = home.executable("acp-test", 0o755);
    home.worker_config(&acp_config(&executor));

    // A shared/sticky operator-supplied root warns, but does not fail the report.
    home.set_mode("", 0o755);
    let report = home.json_report(&url).await;
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    let permissions = check(&report, "home-permissions");
    assert_eq!(permissions["status"], "warn");
    let root = permissions["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == home.path().display().to_string())
        .unwrap();
    assert_eq!(root["status"], "warn");
    assert_eq!(root["mode"], "0755");

    // A permissive managed directory fails closed.
    home.set_mode("", 0o700);
    home.set_mode("worker/tasks", 0o755);
    let report = home.json_report(&url).await;
    assert_eq!(report["ok"], false, "{report}");
    assert_eq!(report["status"], "fail", "{report}");
    let permissions = check(&report, "home-permissions");
    assert_eq!(permissions["status"], "fail");
    let tasks = permissions["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"].as_str().unwrap().ends_with("worker/tasks"))
        .unwrap();
    assert_eq!(tasks["status"], "fail");
    assert_eq!(tasks["mode"], "0755");

    // A permissive credential file fails both permissions and credential loading,
    // and the file's secret is never echoed.
    home.set_mode("worker/tasks", 0o700);
    home.set_mode("worker/credentials.json", 0o644);
    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["status"], "fail", "{report}");
    assert_eq!(check(&report, "auth")["status"], "fail");
    let permissions = check(&report, "home-permissions");
    assert_eq!(permissions["status"], "fail");
    let credentials = permissions["data"]["entries"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| {
            entry["path"]
                .as_str()
                .unwrap()
                .ends_with("worker/credentials.json")
        })
        .unwrap();
    assert_eq!(credentials["status"], "fail");
    assert_eq!(credentials["mode"], "0644");
    assert_no_secret(&[&out, &err], &["worker-bearer-secret"]);
}

#[tokio::test]
async fn doctor_reports_non_not_found_metadata_errors() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    // Replacing the `worker` directory with a regular file makes managed paths below it
    // fail with ENOTDIR, which must be reported rather than treated as absent.
    std::fs::remove_dir_all(home.path().join("worker")).unwrap();
    std::fs::write(home.path().join("worker"), b"not a directory").unwrap();

    let report = home.json_report(&url).await;
    let permissions = check(&report, "home-permissions");
    assert_eq!(permissions["status"], "fail", "{permissions}");
    let entries = permissions["data"]["entries"].as_array().unwrap();
    assert!(
        entries.iter().any(|entry| {
            entry["path"].as_str().unwrap().ends_with("worker/tasks")
                && entry["status"] == "fail"
                && entry["detail"]
                    .as_str()
                    .unwrap()
                    .contains("could not inspect")
        }),
        "ENOTDIR must surface in the checklist: {permissions}"
    );
    let config = check(&report, "worker-config");
    assert_eq!(config["status"], "fail", "{config}");
    assert!(
        config["detail"]
            .as_str()
            .unwrap()
            .contains("could not inspect"),
        "{config}"
    );
}

#[tokio::test]
async fn doctor_without_home_or_credentials_still_reports_hub_and_skips_local_checks() {
    let (url, seen) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let (code, out, err) = run(&["--json", "doctor"], Some(&url), None).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    assert_eq!(check(&report, "hub")["status"], "ok");
    assert_eq!(check(&report, "clock")["status"], "ok");
    let auth = check(&report, "auth");
    assert_eq!(auth["status"], "warn");
    assert_eq!(auth["data"]["source"], "none");
    assert_eq!(check(&report, "worker-config")["status"], "skipped");
    assert_eq!(check(&report, "home-permissions")["status"], "skipped");
    assert_eq!(check(&report, "local-data")["status"], "skipped");
    assert_eq!(check(&report, "remote-mcp-oauth")["status"], "skipped");
    assert!(seen.stats_authorizations().is_empty());

    // A malformed Hub URL fails the Hub and auth checks without aborting local checks.
    let home = TestHome::new();
    let (code, out, err) = run_with_home_env(
        &["--json", "doctor"],
        "http://ignored",
        home.path(),
        &[("MYRLET_HUB_URL", "not-a-hub-url")],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["status"], "fail", "{report}");
    assert_eq!(check(&report, "hub")["status"], "fail");
    assert_eq!(check(&report, "clock")["status"], "skipped");
    assert_eq!(check(&report, "auth")["status"], "fail");
    assert_eq!(check(&report, "remote-mcp-oauth")["status"], "skipped");
    assert!(report.get("hubUrl").is_none(), "{report}");
    assert_eq!(check(&report, "home-permissions")["status"], "ok");
}

#[tokio::test]
async fn doctor_reports_local_data_and_warns_on_large_sqlite_wal() {
    let (url, _) = start_stub(StubConfig::healthy(
        Some(http_date_now()),
        StatsReply::Forbidden,
    ))
    .await;
    let home = TestHome::new();
    home.worker_credential("worker-local-secret", &url);
    home.data_file("worker/tasks/0000000000000000/events.jsonl", b"0123456789");

    // Worker data is reported even when no local Hub database exists.
    let report = home.json_report(&url).await;
    assert_eq!(report["ok"], true, "{report}");
    // Low free space can independently warn on the runner; only check the WAL signal here.
    let local = check(&report, "local-data");
    assert_eq!(local["data"]["path"], home.path().display().to_string());
    assert_eq!(local["data"]["workerDataBytes"], 10);
    assert!(local["data"].get("hubDataBytes").is_none(), "{local}");
    assert_eq!(local["data"]["dataBytes"], 10);
    assert!(local["data"].get("databaseBytes").is_none(), "{local}");
    assert!(local["data"].get("walBytes").is_none(), "{local}");
    assert!(local["data"].get("walThresholdBytes").is_none(), "{local}");
    let free = local["data"]["freeDiskBytes"].as_u64().unwrap();
    let total = local["data"]["totalDiskBytes"].as_u64().unwrap();
    assert!(free <= total, "{local}");
    let detail = local["detail"].as_str().unwrap();
    assert!(detail.contains("no local Hub database"), "{local}");
    assert!(detail.contains("SQLite/WAL size was skipped"), "{local}");

    // An oversized WAL warns without making the overall doctor report unhealthy.
    let database = home.hub_database(b"SQLite format 3\0test");
    let database_bytes = std::fs::metadata(&database).unwrap().len();
    let wal_bytes = 64 * 1024 * 1024 + 1;
    let wal = home.sparse_wal(wal_bytes);
    assert_eq!(std::fs::metadata(&wal).unwrap().len(), wal_bytes);

    let (code, out, err) = run_with_home(&["--json", "doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let report = parse_json(&out);
    assert_eq!(report["ok"], true, "{report}");
    assert_eq!(report["status"], "warn", "{report}");
    let local = check(&report, "local-data");
    assert_eq!(local["status"], "warn", "{local}");
    assert_eq!(local["data"]["databaseBytes"], database_bytes);
    assert_eq!(local["data"]["walBytes"], wal_bytes);
    assert_eq!(local["data"]["walThresholdBytes"], 64 * 1024 * 1024);
    assert!(
        local["data"]["hubDataBytes"].as_u64().unwrap() >= database_bytes + wal_bytes,
        "{local}"
    );
    assert!(
        local["data"]["dataBytes"].as_u64().unwrap() >= database_bytes + wal_bytes + 10,
        "{local}"
    );
    let detail = local["detail"].as_str().unwrap();
    assert!(
        detail.contains("SQLite WAL exceeds 64 MiB threshold"),
        "{local}"
    );
    assert!(detail.contains("hub.sqlite is"), "{local}");
    assert_no_secret(&[&out, &err], &["worker-local-secret"]);

    let (code, out, err) = run_with_home(&["doctor"], &url, None, home.path()).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("[WARN] local-data"), "{out}");
    assert!(out.contains("SQLite WAL exceeds 64 MiB threshold"), "{out}");
    assert_no_secret(&[&out, &err], &["worker-local-secret"]);
}
