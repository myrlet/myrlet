//! Task lists, eligibility, structured context, and event-stream commands.

use crate::support::*;

#[tokio::test]
async fn list_import_workers_show_and_events_watch() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (list, _) = ok(&["tasks", "list", "--json"], &url).await;
    let list: Value = serde_json::from_str(&list).unwrap();
    assert_eq!(list["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(list["tasks"][0]["progressSummary"]["resolvedSteps"], 1);
    // The human list states the reported counts, never a whole-Task prediction.
    let (list, _) = ok(&["tasks", "list"], &url).await;
    assert!(list.contains("steps 1/3 33%"), "{list}");
    assert!(!list.contains("eta"), "{list}");

    let file = temp_json("bundle", r#"{"tasks":[{"title":"A","prompt":"P"}]}"#);
    let (bundle_out, _) = ok(
        &[
            "tasks",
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
    assert!(bundle_out.contains("Eligible now: task_01"), "{bundle_out}");
    let import = hub.all().pop().unwrap();
    assert_eq!(import.path, "/v1/task-bundles/import");

    let (workers, _) = ok(&["--json", "workers", "list"], &url).await;
    let workers: Value = serde_json::from_str(&workers).unwrap();
    assert_eq!(workers["workers"][0]["workerId"], "wkr_000000000000");
    assert_eq!(workers["workers"][0]["name"], "builder");

    let (detail, _) = ok(&["workers", "show", "wkr_000000000000"], &url).await;
    assert!(detail.contains("Approval: approved"), "{detail}");
    assert!(detail.contains("ClaimableTasks: task_02"), "{detail}");
    assert!(detail.contains("Name: builder"), "{detail}");
    assert!(detail.contains("Roles: gpu"), "{detail}");
    assert!(detail.contains("UnknownCapabilities: gone"), "{detail}");
    assert!(
        detail.contains(
            "Inventory: slots=4 capabilities=docker executors=claude(models: claude-sonnet-5-5); codex(default)"
        ),
        "{detail}"
    );

    // `--json` exposes the same ordered Executor-to-model association unchanged.
    let (detail_json, _) = ok(&["--json", "workers", "show", "wkr_000000000000"], &url).await;
    let detail_json: Value = serde_json::from_str(&detail_json).unwrap();
    let executors = &detail_json["worker"]["inventory"]["executors"];
    assert_eq!(executors[0]["kind"], "claude");
    assert_eq!(executors[0]["models"][0], "claude-sonnet-5-5");
    assert_eq!(executors[1]["kind"], "codex");
    assert_eq!(executors[1]["models"], serde_json::json!([]));

    let _ = ok(&["workers", "approve", "wkr_000000000000"], &url).await;
    let approve = hub.all().pop().unwrap();
    assert_eq!(approve.method, "POST");
    assert_eq!(approve.path, "/v1/workers/wkr_000000000000/approve");

    // The removed `workers config` and `workers permission` groups are usage errors.
    for args in [
        vec!["workers", "config", "show", "wkr_000000000000"],
        vec!["workers", "config", "apply", "wkr_000000000000"],
        vec![
            "workers",
            "permission",
            "set",
            "wkr_000000000000",
            "--tier",
            "owner",
        ],
    ] {
        let (code, _, err) = ok_err(&args, &url).await;
        assert_eq!(code, ExitCode::from(2u8), "{args:?}: {err}");
        assert!(err.contains("unknown workers command"), "{args:?}: {err}");
    }

    let (policies, _) = ok(&["--json", "policy", "show"], &url).await;
    let policies: Value = serde_json::from_str(&policies).unwrap();
    assert_eq!(policies["requireWorkerApproval"], true);

    let (changed, _) = ok(&["--json", "policy", "set", "--auto-approve", "true"], &url).await;
    let changed: Value = serde_json::from_str(&changed).unwrap();
    assert_eq!(changed["requireWorkerApproval"], false);
    let patch = hub.all().pop().unwrap();
    assert_eq!(patch.method, "PATCH");
    assert_eq!(patch.path, "/v1/settings/security-trust");
    assert_eq!(patch.body["requireWorkerApproval"], false);

    let (code, _, err) = run(&["policy", "set"], Some(url.as_str()), Some("admin-token")).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--auto-approve"), "{err}");

    let (code, _, err) = ok_err(&["policy", "set", "--auto-apply", "true"], &url).await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--auto-apply"), "{err}");

    let (events, _) = ok(&["events", "watch", "--limit", "1", "--json"], &url).await;
    let lines: Vec<&str> = events.lines().collect();
    assert_eq!(lines.len(), 2, "{events}");
    let snapshot: Value = serde_json::from_str(lines[0]).unwrap();
    let event: Value = serde_json::from_str(lines[1]).unwrap();
    assert_eq!(snapshot["type"], "snapshot");
    assert_eq!(event["type"], "event");
    assert_eq!(event["event"]["seq"], 42);
}

/// A clean EOF must reopen the stream at the last delivered `seq`, not re-anchor.
#[tokio::test]
async fn events_watch_resumes_after_clean_eof_at_last_delivered_cursor() {
    let hub = Hub::default();
    *hub.events_mode.lock().unwrap() = EventsMode::Resume;
    let url = start(hub.clone()).await;

    let (events, _) = ok(&["events", "watch", "--limit", "3", "--json"], &url).await;
    let lines = json_lines(&events);
    assert_eq!(lines.len(), 4, "{events}");
    assert_eq!(lines[0]["type"], "snapshot");
    assert_eq!(lines[1]["event"]["seq"], 42);
    assert_eq!(lines[2]["event"]["seq"], 43);
    assert_eq!(lines[3]["event"]["seq"], 44);
    // Reconnecting is not cursor expiration: only the initial snapshot is emitted.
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
async fn events_watch_reloads_snapshot_only_when_the_cursor_expires() {
    let hub = Hub::default();
    *hub.events_mode.lock().unwrap() = EventsMode::ExpireFirst;
    let url = start(hub.clone()).await;

    let (events, _) = ok(&["events", "watch", "--limit", "1", "--json"], &url).await;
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
async fn tasks_eligibility_reads_claimability_and_blockers() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["tasks", "eligibility", "task_01"], &url).await;
    assert!(human.contains("Claimable: false"), "{human}");
    assert!(human.contains("task_blocker (queued)"), "{human}");

    let (raw, _) = ok(&["tasks", "eligibility", "task_01", "--json"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["taskId"], "task_01");
    assert_eq!(value["claimable"], false);
    assert_eq!(value["blockedBy"][0]["taskId"], "task_blocker");

    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert_eq!(recorded.path, "/v1/tasks/task_01/eligibility");
}

#[tokio::test]
async fn tasks_list_filters_and_stats_render() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (raw, _) = ok(
        &[
            "--json",
            "tasks",
            "list",
            "--status",
            "queued",
            "--workspace",
            "build",
            "--limit",
            "5",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["tasks"][0]["id"], "task_01");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert!(recorded.path.starts_with("/v1/tasks?"), "{}", recorded.path);
    assert!(recorded.path.contains("status=queued"), "{}", recorded.path);
    assert!(
        recorded.path.contains("workspaceId=build"),
        "{}",
        recorded.path
    );
    assert!(recorded.path.contains("limit=5"), "{}", recorded.path);

    // An unknown status is a usage error, before any Hub call.
    let (code, _, err) = run(
        &["tasks", "list", "--status", "bogus"],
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
async fn tasks_submit_passes_structured_context_flags() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (_, _) = ok(
        &[
            "tasks",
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
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/tasks");
    assert_eq!(recorded.body["input"], json!({ "path": "src/lib.rs" }));
    assert_eq!(recorded.body["expectedOutput"], json!({ "ok": true }));
    assert_eq!(
        recorded.body["externalReferences"],
        json!(["https://example.test/spec", "https://example.test/other"])
    );

    // A non-JSON --input is a usage error rather than a silent string coercion.
    let (code, _, err) = run(
        &[
            "tasks", "submit", "--title", "T", "--prompt", "P", "--input", "not-json",
        ],
        Some(&url),
        Some("t"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8));
    assert!(err.contains("--input"), "{err}");
}

/// The startup prompt's structured-context command must expose `input`/`expectedOutput`/
/// `externalReferences`, which the human-readable default omits. This executes the exact
/// command string the prompt names, with the built binary, against a Task carrying a unique
/// marker in `input`.
#[tokio::test(flavor = "multi_thread")]
async fn the_prompt_structured_context_command_reads_the_stored_input() {
    const TASK_ID: &str = "task_structured";
    let marker = format!("structured-marker-{}", std::process::id());
    let input = json!({ "marker": marker });
    let hub = Hub::with_task_input(input.clone());
    let url = start(hub.clone()).await;

    // Submit a Task carrying the unique marker in structured input.
    let input_arg = input.to_string();
    let submitted = run_binary(
        &[
            "tasks",
            "submit",
            "--title",
            "Structured",
            "--prompt",
            "Read the context.",
            "--input",
            input_arg.as_str(),
        ],
        &url,
    )
    .await;
    assert!(
        submitted.status.success(),
        "{}",
        String::from_utf8_lossy(&submitted.stderr)
    );
    let recorded = hub.all().pop().expect("the submit reached the stub Hub");
    assert_eq!(recorded.body["input"]["marker"], marker);

    // Build the real startup prompt and take the exact command line it tells the Harness to
    // run, rather than a hand-written variant.
    let task: TaskDefinition = serde_json::from_value(json!({
        "title": "Structured",
        "prompt": "Read the context.",
        "input": input,
    }))
    .expect("task definition");
    let request = SubmitRequest {
        task_id: myrlet_protocol::TaskId::new(TASK_ID),
        task,
        task_dir: PathBuf::from("/tmp/myrlet-structured-context"),
        executor_kind: ExecutorKind::Process,
        startup_prompt: String::new(),
        hub_url: None,
        hub_ca_file: None,
    };
    let prompt = build_startup_prompt(&request).expect("startup prompt");
    let command = prompt
        .lines()
        .map(str::trim)
        .find(|line| line.starts_with("myrlet --json tasks show"))
        .expect("the prompt names the structured-context command");
    let args: Vec<&str> = command.split_whitespace().skip(1).collect();
    assert_eq!(args, ["--json", "tasks", "show", TASK_ID]);

    let shown = run_binary(&args, &url).await;
    assert!(
        shown.status.success(),
        "{}",
        String::from_utf8_lossy(&shown.stderr)
    );
    let stdout = String::from_utf8(shown.stdout).expect("utf8 stdout");
    assert!(
        stdout.contains(&marker),
        "the stored structured input is printed: {stdout}"
    );
    let parsed: Value = serde_json::from_str(&stdout).expect("--json output");
    assert_eq!(parsed["task"]["task"]["input"]["marker"], marker);
}

fn json_lines(output: &str) -> Vec<Value> {
    output
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

/// Run the built `myrlet` binary against the stub Hub.
async fn run_binary(args: &[&str], url: &str) -> std::process::Output {
    tokio::process::Command::new(env!("CARGO_BIN_EXE_myrlet"))
        .args(args)
        .env("MYRLET_HUB_URL", url)
        .env("MYRLET_ADMIN_TOKEN", "admin-token")
        .env_remove("MYRLET_HOME")
        .output()
        .await
        .expect("run the built CLI binary")
}
