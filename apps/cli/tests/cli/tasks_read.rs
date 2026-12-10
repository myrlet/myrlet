//! Task lists, eligibility, structured input, workers, policy, and watch.

use crate::support::*;

#[tokio::test]
async fn list_import_workers_show_and_watch() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (list, _) = ok(&["list", "tasks", "--json"], &url).await;
    let list: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(list["tasks"][0]["progressSummary"]["resolvedSteps"], 1);
    let (list, _) = ok(&["list", "tasks"], &url).await;
    assert!(list.contains("steps 1/3 33%"), "{list}");
    assert!(!list.contains("eta"), "{list}");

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
            "Inventory: slots=4 capabilities=docker executors=claude(models: claude-sonnet-5-5); codex(default)"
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
        assert!(err.contains("unknown command"), "{args:?}: {err}");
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
    assert_eq!(event["event"]["seq"], 42);
}

/// A clean EOF must reopen the stream at the last delivered `seq`, not re-anchor.
#[tokio::test]
async fn watch_resumes_after_clean_eof_at_last_delivered_cursor() {
    let hub = Hub::default();
    *hub.events_mode.lock().unwrap() = EventsMode::Resume;
    let url = start(hub.clone()).await;

    let (events, _) = ok(&["watch", "--limit", "3", "--json"], &url).await;
    let lines = json_lines(&events);
    assert_eq!(lines.len(), 4, "{events}");
    assert_eq!(lines[0]["type"], "snapshot");
    assert_eq!(lines[1]["event"]["seq"], 42);
    assert_eq!(lines[2]["event"]["seq"], 43);
    assert_eq!(lines[3]["event"]["seq"], 44);
    assert_eq!(
        lines
            .iter()
            .filter(|line| line["type"] == "snapshot")
            .count(),
        1,
        "{events}"
    );

    let requests = hub.all();
    let event_requests: Vec<&Recorded> = requests
        .iter()
        .filter(|request| request.path == "/v1/events")
        .collect();
    assert_eq!(event_requests.len(), 2, "{requests:?}");
    assert_eq!(event_requests[0].last_event_id.as_deref(), Some("41"));
    assert_eq!(event_requests[1].last_event_id.as_deref(), Some("43"));
}

/// Only `410 CursorExpired` re-anchors; the reopen uses the fresh snapshot cursor.
#[tokio::test]
async fn watch_reloads_snapshot_only_when_the_cursor_expires() {
    let hub = Hub::default();
    *hub.events_mode.lock().unwrap() = EventsMode::ExpireFirst;
    let url = start(hub.clone()).await;

    let (events, _) = ok(&["watch", "--limit", "1", "--json"], &url).await;
    let lines = json_lines(&events);
    assert_eq!(lines.len(), 3, "{events}");
    assert_eq!(lines[0]["type"], "snapshot");
    assert_eq!(lines[1]["type"], "snapshot");
    assert_eq!(lines[2]["event"]["seq"], 45);

    let requests = hub.all();
    let event_requests: Vec<&Recorded> = requests
        .iter()
        .filter(|request| request.path == "/v1/events")
        .collect();
    assert_eq!(event_requests.len(), 2, "{requests:?}");
    assert_eq!(event_requests[0].last_event_id.as_deref(), Some("41"));
    assert_eq!(event_requests[1].last_event_id.as_deref(), Some("41"));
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

fn json_lines(output: &str) -> Vec<Value> {
    output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}
