//! Task lists, eligibility, structured input, workers, policy, and watch.

use crate::support::*;

#[tokio::test]
async fn list_import_workers_show_and_watch() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (list, _) = ok(&["list", "tasks", "--json"], &url).await;
    let list: Value = serde_json::from_str(&list).unwrap();
    assert_json_keys(
        &list,
        &["nextCursor", "tasks", "totalTasks", "truncated"],
        "list tasks",
    );
    assert_json_keys(
        &list["tasks"][0],
        &[
            "activityCount",
            "archivedAtMs",
            "blockedBy",
            "cancelState",
            "claimReleasedAtMs",
            "claimedWorkerId",
            "controlAvailable",
            "createdAtMs",
            "dependencies",
            "depth",
            "executorKind",
            "finishedAtMs",
            "id",
            "parentTaskId",
            "priority",
            "role",
            "rootTaskId",
            "rounds",
            "slotId",
            "sourceTaskId",
            "spaceId",
            "status",
            "subtree",
            "title",
            "updatedAtMs",
            "workerOnline",
        ],
        "list tasks summary",
    );
    assert_eq!(list["totalTasks"], 1);
    assert_eq!(list["truncated"], false);
    assert_eq!(list["nextCursor"], Value::Null);
    assert_eq!(list["tasks"][0]["priority"], "normal");
    assert_eq!(list["tasks"][0]["role"], Value::Null);
    assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(list["tasks"][0]["rounds"]["observed"], 1);
    let (list, _) = ok(&["list", "tasks"], &url).await;
    assert!(list.contains("ROUNDS"), "{list}");

    let file = temp_json("bundle", r#"{"tasks":[{"title":"A","prompt":"P"}]}"#);
    let (bundle_out, _) = ok(
        &[
            "import",
            "--file",
            file.path().to_str().unwrap(),
            "--idempotency-key",
            "b1",
        ],
        &url,
    )
    .await;
    assert!(bundle_out.contains("Imported 1 task"), "{bundle_out}");
    assert!(
        bundle_out.contains("Eligible now: R1DX502S605EFK24"),
        "{bundle_out}"
    );
    assert_eq!(hub.all().pop().unwrap().path, "/v1/task-bundles/import");

    let (workers, _) = ok(&["--json", "list", "workers"], &url).await;
    let workers: Value = serde_json::from_str(&workers).unwrap();
    assert_eq!(workers["workers"][0]["workerId"], "0000000000000000");
    assert_eq!(workers["workers"][0]["name"], "builder");

    let (detail, _) = ok(&["show", "worker:0000000000000000"], &url).await;
    assert!(detail.contains("Approval: approved"), "{detail}");
    assert!(
        detail.contains("ClaimableTasks: H0JDJ76PRKWAXKWK"),
        "{detail}"
    );
    assert!(detail.contains("UnknownCapabilities: gone"), "{detail}");
    assert!(
        detail.contains(
            "Inventory: slots=4 osFamily=linux capabilities=docker executors=claude(models: claude-sonnet-5-5); codex(default)"
        ),
        "{detail}"
    );

    let _ = ok(&["approve", "worker:0000000000000000"], &url).await;
    let approve = hub.all().pop().unwrap();
    assert_eq!(approve.method, "POST");
    assert_eq!(approve.path, "/v1/workers/0000000000000000/approve");

    // Removed groups are no longer commands.
    for args in [
        vec!["workers", "config", "show", "0000000000000000"],
        vec!["workers", "permission", "set", "0000000000000000"],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("unrecognized subcommand"), "{args:?}: {err}");
    }

    let (policies, _) = ok(&["--json", "show", "policy"], &url).await;
    let policies: Value = serde_json::from_str(&policies).unwrap();
    assert_eq!(policies["requireWorkerApproval"], true);

    let (changed, _) = ok(
        &["--json", "update", "policy", "--auto-approve", "true"],
        &url,
    )
    .await;
    let changed: Value = serde_json::from_str(&changed).unwrap();
    assert_eq!(changed["requireWorkerApproval"], false);
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.method, "PATCH");
    assert_eq!(patch.path, "/v1/settings/security-trust");
    assert_eq!(patch.body["requireWorkerApproval"], false);

    let (code, _, err) = run(
        &["update", "policy"],
        Some(url.as_str()),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--auto-approve"), "{err}");

    let (code, _, err) = ok_err(&["update", "policy", "--auto-apply", "true"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--auto-apply"), "{err}");

    let (watched, _) = ok(&["watch", "--limit", "1", "--json"], &url).await;
    let lines: Vec<&str> = watched.lines().collect();
    assert_eq!(lines.len(), 2, "{watched}");
    let snapshot: Value = serde_json::from_str(lines[0]).unwrap();
    let event: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(event["type"], "event");
    assert_eq!(event["event"]["kind"], "task.updated");
}

#[tokio::test]
async fn show_and_update_runtime_settings() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (shown, _) = ok(&["show", "settings"], &url).await;
    assert!(
        shown.contains("McpMode: read_only [source=default, default=read_only]"),
        "{shown}"
    );
    let get_settings = hub.all().pop().unwrap();
    assert_eq!(get_settings.method, "GET");
    assert_eq!(get_settings.path, "/v1/settings/runtime");

    let (updated, _) = ok(
        &[
            "--json",
            "update",
            "settings",
            "--archive-retention-days",
            "30",
            "--mcp-mode",
            "light_actions",
            "--mcp-allow-admin-token",
            "true",
            "--mcp-allowed-subject",
            "alice",
            "--mcp-allowed-subject",
            "carol",
            "--mcp-allowed-email",
            "bob@example.test",
        ],
        &url,
    )
    .await;
    let updated: Value = serde_json::from_str(&updated).unwrap();
    assert_eq!(updated["archiveRetentionDays"]["value"], 30);
    assert_eq!(updated["mcpMode"]["value"], "light_actions");
    let patch_settings = hub.all().pop().unwrap();
    assert_eq!(patch_settings.method, "PATCH");
    assert_eq!(patch_settings.path, "/v1/settings/runtime");
    assert_eq!(patch_settings.body["archiveRetentionDays"], 30);
    assert_eq!(patch_settings.body["mcpMode"], "light_actions");
    assert_eq!(patch_settings.body["mcpAllowAdminToken"], true);
    assert_eq!(
        patch_settings.body["mcpOAuthAllowedSubjects"],
        json!(["alice", "carol"])
    );
    assert_eq!(
        patch_settings.body["mcpOAuthAllowedEmails"],
        json!(["bob@example.test"])
    );

    let _ = ok(
        &["update", "settings", "--clear-archive-retention-days"],
        &url,
    )
    .await;
    let clear_settings = hub.all().pop().unwrap();
    assert_eq!(clear_settings.path, "/v1/settings/runtime");
    assert_eq!(clear_settings.body["archiveRetentionDays"], Value::Null);
    assert!(clear_settings.body.get("mcpMode").is_none());

    let (code, _, err) = ok_err(&["update", "settings"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("at least one runtime setting flag"), "{err}");
    let (code, _, err) = ok_err(
        &[
            "update",
            "settings",
            "--archive-retention-days",
            "30",
            "--clear-archive-retention-days",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("cannot be used with"), "{err}");
}

#[tokio::test]
async fn global_watch_refreshes_after_clean_eof() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (events, _) = ok(&["watch", "--limit", "3", "--json"], &url).await;
    let lines = json_lines(&events);
    assert_eq!(
        lines.iter().map(|line| &line["type"]).collect::<Vec<_>>(),
        ["snapshot", "event", "event", "snapshot", "event"]
    );
    assert!(hub.all().iter().all(|r| r.last_event_id.is_none()));
}

#[tokio::test]
async fn global_watch_reconnects_when_the_snapshot_read_is_retryable() {
    let hub = Hub::default();
    *hub.snapshot_failures.lock().unwrap() = 1;
    let url = start(hub.clone()).await;

    // The first connection's Snapshot read answers `503`; watch must drop that stream,
    // back off, and refresh on a new connection instead of failing the command.
    let (events, err) = ok(&["watch", "--limit", "1", "--json"], &url).await;
    assert_eq!(err, "");
    let lines = json_lines(&events);
    assert_eq!(
        lines.iter().map(|line| &line["type"]).collect::<Vec<_>>(),
        ["snapshot", "event"],
        "{events}"
    );
    let requests = hub.all();
    let paths: Vec<_> = requests.iter().map(|r| r.path.as_str()).collect();
    assert_eq!(
        paths,
        ["/v1/events", "/v1/snapshot", "/v1/events", "/v1/snapshot"]
    );
}

#[tokio::test]
async fn eligibility_reads_claimability_and_blockers() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["eligibility", "R1DX502S605EFK24"], &url).await;
    assert!(human.contains("Claimable: false"), "{human}");
    assert!(human.contains("6KGP7KHKSXMDPYD8 (queued)"), "{human}");

    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert_eq!(recorded.path, "/v1/tasks/R1DX502S605EFK24/eligibility");
}

#[tokio::test]
async fn list_tasks_filters_and_stats_render() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (raw, _) = ok(
        &[
            "--json", "list", "tasks", "--status", "queued", "--space", "build", "--limit", "5",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["tasks"][0]["id"], "R1DX502S605EFK24");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert!(recorded.path.starts_with("/v1/tasks?"), "{}", recorded.path);
    assert!(recorded.path.contains("status=queued"), "{}", recorded.path);
    assert!(recorded.path.contains("spaceId=build"), "{}", recorded.path);
    assert!(recorded.path.contains("limit=5"), "{}", recorded.path);

    let (code, _, err) = run(
        &["list", "tasks", "--status", "bogus"],
        Some(&url),
        Some("t"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--status"), "{err}");

    let (human, _) = ok(&["stats"], &url).await;
    assert!(human.contains("Workers: 1 online"), "{human}");
    assert!(human.contains("dependency-ready 1"), "{human}");
    assert!(
        human
            .lines()
            .last()
            .is_some_and(|line| line.starts_with("Onboarding:") && line.contains("prompt:hub")),
        "{human}"
    );

    let (raw, _) = ok(&["--json", "stats"], &url).await;
    serde_json::from_str::<Value>(&raw).unwrap();
    assert!(!raw.contains("Onboarding:"), "{raw}");
}

#[tokio::test]
async fn stats_usage_sends_filters_renders_and_validates() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (raw, _) = ok(
        &[
            "--json", "stats", "--usage", "--space", "ops", "--since", "24h",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["tasks"]["total"], 4);
    assert_eq!(value["tasks"]["failed"], 1);
    assert_eq!(value["rounds"]["durationMs"]["p90"], 4_000);
    assert_eq!(value["tokens"]["cacheHitRate"], 0.7);
    assert_eq!(value["models"][0]["executorKind"], "pi");
    assert_eq!(value["workers"][0]["workerId"], "0000000000000000");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert_eq!(recorded.path, "/v1/stats/usage?spaceId=ops&since=24h");

    let (human, _) = ok(&["stats", "--usage"], &url).await;
    assert!(
        human.contains("Tasks: 4 total (finished 2, failed 1, cancelled 1)"),
        "{human}"
    );
    assert!(human.contains("median=2000ms"), "{human}");
    assert!(
        human.contains("unknown (pi)  tasks=2  settledRounds=3  median=1500ms"),
        "{human}"
    );
    assert!(human.contains("cacheHitRate=70.00%"), "{human}");
    assert!(human.contains("0000000000000000  tasks=2"), "{human}");
    assert!(
        human
            .lines()
            .last()
            .is_some_and(|line| line.starts_with("Onboarding:") && line.contains("prompt:hub")),
        "{human}"
    );
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.path, "/v1/stats/usage");

    // --since is validated locally as a usage error and never reaches the Hub.
    let before = hub.all().len();
    let (code, _, err) = run(
        &["stats", "--usage", "--since", "bogus"],
        Some(&url),
        Some("t"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--since"), "{err}");
    // --space and --since require --usage.
    let (code, _, err) = run(&["stats", "--space", "ops"], Some(&url), Some("t")).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--usage"), "{err}");
    assert_eq!(hub.all().len(), before);
}
#[tokio::test]
async fn submit_passes_structured_context_flags() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (_, _) = ok(
        &[
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--input",
            r#"{"path":"src/lib.rs"}"#,
            "--expected-output",
            r#"{"ok":true}"#,
            "--ref",
            "https://example.test/spec",
            "--ref",
            "https://example.test/other",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.body["input"], json!({ "path": "src/lib.rs" }));
    assert_eq!(recorded.body["expectedOutput"], json!({ "ok": true }));
    assert_eq!(
        recorded.body["externalReferences"],
        json!(["https://example.test/spec", "https://example.test/other"])
    );

    let (code, _, err) = run(
        &[
            "submit", "--title", "T", "--prompt", "P", "--input", "not-json",
        ],
        Some(&url),
        Some("t"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--input"), "{err}");
}

#[tokio::test]
async fn show_json_exposes_stored_structured_input() {
    let marker = format!("structured-marker-{}", std::process::id());
    let hub = Hub::with_task_input(json!({ "marker": marker }));
    let url = start(hub.clone()).await;
    let (stdout, _) = ok(&["--json", "show", "R1DX502S605EFK24"], &url).await;
    let parsed: Value = serde_json::from_str(&stdout).expect("--json output");
    assert_eq!(parsed["task"]["task"]["input"]["marker"], marker);
}

#[tokio::test]
async fn tree_sends_only_explicit_traversal_options() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let id = "R1DX502S605EFK24";
    let path = format!("/v1/tasks/{id}/tree");
    for (options, query) in [
        (vec![], ""),
        (vec!["--limit", "3"], "?limit=3"),
        (
            vec!["--direction", "ancestors", "--max-depth", "2"],
            "?direction=ancestors&maxDepth=2",
        ),
    ] {
        let mut args = vec!["tree", id];
        args.extend(options);
        let _ = ok_err(&args, &url).await;
        assert_eq!(hub.all().last().unwrap().path, format!("{path}{query}"));
    }
}
