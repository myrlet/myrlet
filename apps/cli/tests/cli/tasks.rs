//! Task submission, show, cancellation, activity, retry, and workspace catalog commands.

use crate::support::*;

#[tokio::test]
async fn submit_omits_preferred_model_when_the_default_is_selected() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let _ = ok(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--idempotency-key",
            "k-default",
        ],
        &url,
    )
    .await;
    let create = hub.all().pop().unwrap();
    assert!(
        create.body["execution"].get("preferredModel").is_none(),
        "a default submission must omit preferredModel: {}",
        create.body
    );
}

#[tokio::test]
async fn submit_show_and_update() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--idempotency-key",
            "k1",
            "--preferred-executor-kind",
            "codex",
            "--preferred-model",
            "unlisted-model-xyz",
        ],
        &url,
    )
    .await;
    assert!(human.contains("Status: queued"), "{human}");
    let create = hub.all().pop().unwrap();
    assert_eq!(create.method, "POST");
    assert_eq!(create.path, "/v1/tasks");
    assert_eq!(create.key.as_deref(), Some("k1"));
    assert_eq!(create.body["title"], "T");
    assert_eq!(create.body["routing"]["preferredExecutorKind"], "codex");
    // The advertised model list is advisory: an explicit unlisted string passes verbatim.
    assert_eq!(
        create.body["execution"]["preferredModel"],
        "unlisted-model-xyz"
    );

    // The removed `--preferred-executor-id` flag is refused, and an unknown kind is a usage error.
    let (code, _, err) = ok_err(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--preferred-executor-id",
            "exec_1",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    let (code, _, err) = ok_err(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--preferred-executor-kind",
            "bogus",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--preferred-executor-kind"), "{err}");

    // Inline submit validates routing values exactly like update does.
    for (flag, value, needle) in [
        ("--capability", "Bad_Name", "--capability"),
        (
            "--preferred-worker-id",
            "not-a-worker",
            "--preferred-worker-id",
        ),
        ("--preferred-role", "", "--preferred-role"),
    ] {
        let (code, _, err) = ok_err(
            &[
                "tasks", "submit", "--title", "T", "--prompt", "P", flag, value,
            ],
            &url,
        )
        .await;
        assert_eq!(code, ExitCode::from(2u8), "{flag} {value:?}: {err}");
        assert!(err.contains(needle), "{flag} {value:?}: {err}");
    }

    let (human, _) = ok(&["tasks", "show", "task_01"], &url).await;
    assert!(human.contains("Root: task_01"), "{human}");
    assert!(human.contains("Owner: wkr_000000000000"), "{human}");
    assert!(human.contains("  Worker: wkr_000000000000"), "{human}");
    assert!(human.contains("  Slot: slot-1"), "{human}");
    assert!(human.contains("  ExecutorKind: claude"), "{human}");
    assert!(human.contains("Result:"), "{human}");
    assert!(human.contains("  # Findings"), "{human}");
    assert!(human.contains("HarnessSummary: wrapped up"), "{human}");
    assert!(human.contains("Progress:"), "{human}");
    // Steps keep their own status, index order, and reported times.
    assert!(human.contains("  1 Build Worker [done]"), "{human}");
    assert!(human.contains("  2 Run tests [running]"), "{human}");
    assert!(human.contains("  3 Review results [pending]"), "{human}");
    assert!(human.contains("detail: Checking reconnect"), "{human}");
    assert!(human.contains("EstimateMin: 10"), "{human}");
    assert!(human.contains("EstimateMin: 5"), "{human}");
    assert!(human.contains("EstimateMin: 2"), "{human}");
    assert!(
        human.contains("StartedAtMs: 4000  EndedAtMs: none"),
        "{human}"
    );
    assert!(!human.contains("EstimatedEndAtMs"), "{human}");
    assert!(human.contains("ActivityCount: 3"), "{human}");
    assert!(human.contains("Run:"), "{human}");
    assert!(human.contains("  Model: claude-sonnet"), "{human}");
    assert!(human.contains("  Usage: input=1200 output=340"), "{human}");
    let (json_out, _) = ok(&["--json", "tasks", "show", "task_01"], &url).await;
    let show: Value = serde_json::from_str(&json_out).unwrap();
    assert_eq!(show["task"]["claimedWorkerId"], "wkr_000000000000");
    assert_eq!(show["task"]["slotId"], "slot-1");
    assert_eq!(show["task"]["executorKind"], "claude");
    assert_eq!(show["task"]["deliverable"]["summary"], "wrapped up");
    assert_eq!(show["task"]["progress"][1]["status"], "running");
    assert_eq!(show["task"]["progress"][1]["estimateMin"], 5);
    assert!(show["task"]["progress"][1]
        .get("estimatedEndAtMs")
        .is_none());
    assert_eq!(show["task"]["activityCount"], 3);
    assert_eq!(show["task"]["run"]["executorKind"], "claude");
    assert_eq!(show["task"]["deliverable"]["result"]["sha256"], "abc123");

    let _ = ok(
        &[
            "tasks",
            "update",
            "task_01",
            "--depends-on",
            "task_a",
            "--idempotency-key",
            "u1",
        ],
        &url,
    )
    .await;
    let update = hub.all().pop().unwrap();
    assert_eq!(update.method, "POST");
    assert_eq!(update.path, "/v1/tasks/task_01");
    assert_eq!(update.body["dependencies"], json!(["task_a"]));

    // Every `--expected-version` flag is gone.
    let (code, _, err) = ok_err(
        &["tasks", "update", "task_01", "--expected-version", "3"],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--expected-version"), "{err}");

    let file = temp_json("submit-file", r#"{"title":"From file","prompt":"Do it"}"#);
    let _ = ok(
        &[
            "tasks",
            "submit",
            "--file",
            file.path().to_str().unwrap(),
            "--idempotency-key",
            "s1",
        ],
        &url,
    )
    .await;
    let from_file = hub.all().pop().unwrap();
    assert_eq!(from_file.body["title"], "From file");
}

#[tokio::test]
async fn ambiguous_submit_errors_preserve_the_generated_idempotency_key() {
    let hub = Hub::default();
    *hub.submit_reply.lock().unwrap() = SubmitReply::ServerError;
    let url = start(hub.clone()).await;
    let (code, _, err) = run(
        &["tasks", "submit", "--title", "T", "--prompt", "P"],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let key = hub
        .all()
        .pop()
        .expect("the submit request was sent")
        .key
        .expect("submit always sends an idempotency key");
    assert!(
        err.contains(&format!("retry with --idempotency-key {key}")),
        "an ambiguous submit must report the exact key it used: {err}"
    );
}

#[tokio::test]
async fn undecodable_successful_submit_reports_the_exact_idempotency_key() {
    let hub = Hub::default();
    *hub.submit_reply.lock().unwrap() = SubmitReply::InvalidJson;
    let url = start(hub).await;
    let (code, _, err) = run(
        &[
            "tasks",
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--idempotency-key",
            "fixed-key-1",
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("could not decode a Hub response"), "{err}");
    assert!(
        err.contains("retry with --idempotency-key fixed-key-1"),
        "a success whose body cannot be decoded must keep the key: {err}"
    );
}

#[tokio::test]
async fn cancel_finish_and_take_write_without_a_version_fetch() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let _ = ok(
        &["tasks", "cancel", "task_01", "--reason", "no longer needed"],
        &url,
    )
    .await;
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "cancel no longer pre-reads the Task");
    assert_eq!(requests[0].path, "/v1/tasks/task_01/cancel");
    assert_eq!(requests[0].body["reason"], "no longer needed");
    assert!(
        requests[0]
            .key
            .as_deref()
            .is_some_and(|key| key.starts_with("myrlet-")),
        "a generated key is sent"
    );

    let _ = ok(
        &["tasks", "finish", "task_01", "--idempotency-key", "f1"],
        &url,
    )
    .await;
    let requests = hub.all();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].path, "/v1/tasks/task_01/finish");
    assert_eq!(requests[1].body, json!({}));
    assert_eq!(requests[1].key.as_deref(), Some("f1"));

    let (human, _) = ok(
        &["tasks", "take", "task_01", "--idempotency-key", "t1"],
        &url,
    )
    .await;
    assert!(human.contains("Owner: wkr_000000000000"), "{human}");
    let requests = hub.all();
    assert_eq!(requests.len(), 3);
    assert_eq!(requests[2].method, "POST");
    assert_eq!(requests[2].path, "/v1/tasks/task_01/owner");
    assert_eq!(requests[2].key.as_deref(), Some("t1"));
}

#[tokio::test]
async fn activity_reads_the_task_scoped_timeline() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["tasks", "activity", "task_01"], &url).await;
    assert!(human.contains("Task: task_01"), "{human}");
    assert!(
        human.contains("[0] message assistant completed do the thing"),
        "{human}"
    );
    assert!(
        human.contains("[1] toolCall completed Read error=unknown"),
        "a missing isError must not render as false: {human}"
    );
    assert!(
        human.contains("[2] command completed exit=1 error=true cargo test"),
        "a reported error must stay true: {human}"
    );
    assert!(
        human.contains("[3] error the model call failed"),
        "a Harness error is its own timeline item: {human}"
    );
    assert!(
        human.contains("[4] notification background task completed"),
        "a Harness notification is its own timeline item: {human}"
    );
    assert_eq!(hub.all().pop().unwrap().path, "/v1/tasks/task_01/activity");

    let (paged, _) = ok(
        &[
            "--json", "tasks", "activity", "task_01", "--after", "4", "--limit", "10",
        ],
        &url,
    )
    .await;
    let paged: Value = serde_json::from_str(&paged).unwrap();
    assert_eq!(paged["nextSeq"], 2);
    assert_eq!(paged["items"][0]["kind"], "message");
}

#[tokio::test]
async fn retry_resubmits_the_source_definition_as_a_new_linked_task() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &["tasks", "retry", "task_01", "--idempotency-key", "retry-1"],
        &url,
    )
    .await;
    assert!(human.contains("Status: queued"), "{human}");

    let requests = hub.all();
    assert_eq!(requests.len(), 2, "one read, one submit");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/tasks/task_01");
    let submit = &requests[1];
    assert_eq!(submit.method, "POST");
    assert_eq!(submit.path, "/v1/tasks", "a retry uses the submit route");
    assert_eq!(submit.key.as_deref(), Some("retry-1"));
    assert_eq!(submit.body["title"], "Verify the build");
    assert_eq!(submit.body["prompt"], "Run the test suite.");
    assert_eq!(submit.body["sourceTaskId"], "task_01");
    assert!(submit.body["clientRef"].is_null());
    assert!(
        !requests
            .iter()
            .any(|request| request.path.ends_with("/cancel") || request.path.ends_with("/finish")),
        "a retry never cancels or replaces the source"
    );

    // A related-Task summary carries no definition, so the retry refuses locally.
    let (code, _, err) = ok_err(&["tasks", "retry", "task_related"], &url).await;
    assert_eq!(code, ExitCode::from(1u8));
    assert!(err.contains("not readable in full"), "{err}");
}

#[tokio::test]
async fn workspaces_manage_the_catalog_and_tasks_filter_by_workspace() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (raw, _) = ok(&["--json", "workspaces", "list"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["workspaces"][0]["id"], "general");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert_eq!(recorded.path, "/v1/workspaces");

    let (raw, _) = ok(
        &["--json", "workspaces", "add", "ops", "--name", "Operations"],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "ops");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/workspaces");
    assert_eq!(recorded.body["id"], "ops");
    assert_eq!(recorded.body["name"], "Operations");

    let (_raw, _) = ok(
        &[
            "--json",
            "workspaces",
            "update",
            "ops",
            "--name",
            "Build Ops",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PATCH");
    assert_eq!(recorded.path, "/v1/workspaces/ops");
    assert_eq!(recorded.body["name"], "Build Ops");

    let (raw, _) = ok(&["--json", "workspaces", "remove", "ops"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["removed"], true);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, "/v1/workspaces/ops");
}
