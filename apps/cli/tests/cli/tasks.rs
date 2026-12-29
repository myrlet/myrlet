//! Task submission, show, cancellation, activity, retry, and Space catalog commands.

use crate::support::*;

#[tokio::test]
async fn create_draft_and_trigger_it_manually() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &[
            "create",
            "task",
            "--title",
            "Center the empty canvas",
            "--space",
            "ops",
            "--idempotency-key",
            "draft-1",
        ],
        &url,
    )
    .await;
    assert!(human.contains("Status: draft"), "{human}");
    let create = hub.all().pop().unwrap();
    assert_eq!(create.method, "POST");
    assert_eq!(create.path, "/v1/tasks/drafts");
    assert_eq!(create.key.as_deref(), Some("draft-1"));
    assert_eq!(create.body["title"], "Center the empty canvas");
    assert_eq!(create.body["spaceId"], "ops");
    assert_eq!(create.body["prompt"], "");
    assert!(
        create.body.get("repeat").is_none(),
        "scheduling fields are separate Schedules"
    );
    assert_eq!(create.body["prompt"], "");

    let (human, _) = ok(
        &[
            "trigger",
            "R1DX502S605EFK24",
            "--idempotency-key",
            "release-A",
        ],
        &url,
    )
    .await;
    assert!(human.contains("Status: queued"), "{human}");
    assert!(!human.contains("NextDraft"), "{human}");
    let trigger = hub.all().pop().unwrap();
    assert_eq!(trigger.method, "POST");
    assert_eq!(trigger.path, "/v1/tasks/R1DX502S605EFK24/trigger");
    assert_eq!(trigger.key.as_deref(), Some("release-A"));
    assert_eq!(trigger.body, json!({}));
}

#[tokio::test]
async fn submit_omits_preferred_model_when_the_default_is_selected() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let _ = ok(
        &[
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
async fn submit_json_returns_the_unwrapped_task_receipt_shape() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (raw, err) = ok(
        &[
            "--json",
            "submit",
            "--title",
            "JSON contract",
            "--prompt",
            "Verify the receipt shape.",
            "--idempotency-key",
            "submit-json",
        ],
        &url,
    )
    .await;
    assert_eq!(err, "");
    let receipt: Value = serde_json::from_str(&raw).unwrap();
    assert_json_keys(&receipt, &["id", "ownerWorkerId", "status"], "submit");
    assert_eq!(receipt["id"], "R1DX502S605EFK24");
    assert_eq!(receipt["status"], "queued");
    assert_eq!(receipt["ownerWorkerId"], "0000000000000000");
    assert!(
        receipt.get("task").is_none() && receipt.get("eligible").is_none(),
        "submit prints the unwrapped TaskReceipt: {receipt}"
    );

    let request = hub.all().pop().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/tasks");
    assert_eq!(request.key.as_deref(), Some("submit-json"));
}

#[tokio::test]
async fn submit_show_and_update() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &[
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
    assert_eq!(
        create.body["execution"]["preferredModel"],
        "unlisted-model-xyz"
    );

    // The removed `--preferred-executor-id` flag is refused, and an unknown kind is a usage error.
    let (code, _, err) = ok_err(
        &[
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
    ] {
        let (code, _, err) = ok_err(
            &["submit", "--title", "T", "--prompt", "P", flag, value],
            &url,
        )
        .await;
        assert_eq!(code, ExitCode::from(2u8), "{flag} {value:?}: {err}");
        assert!(err.contains(needle), "{flag} {value:?}: {err}");
    }

    let (human, _) = ok(&["show", "R1DX502S605EFK24"], &url).await;
    assert!(human.contains("Root: R1DX502S605EFK24"), "{human}");
    assert!(human.contains("Owner: 0000000000000000"), "{human}");
    assert!(human.contains("  Worker: 0000000000000000"), "{human}");
    assert!(human.contains("  Slot: slot-1"), "{human}");
    assert!(human.contains("  ExecutorKind: claude"), "{human}");
    assert!(
        human.contains("  EndOutcome: completed"),
        "the final native turn's observed ending is shown: {human}"
    );
    assert!(human.contains("Result:"), "{human}");
    assert!(human.contains("  # Findings"), "{human}");
    assert!(human.contains("Rounds:"), "{human}");
    assert!(human.contains("  Current: 2"), "{human}");
    assert!(human.contains("  Observed: 2"), "{human}");
    assert!(human.contains("  Settled: 1"), "{human}");
    assert!(human.contains("ActivityCount: 3"), "{human}");
    let (json_out, _) = ok(&["--json", "show", "R1DX502S605EFK24"], &url).await;
    let show: Value = serde_json::from_str(&json_out).unwrap();
    assert_json_keys(&show, &["related", "relatedTruncated", "task"], "show");
    assert_eq!(show["related"], json!([]));
    assert_eq!(show["relatedTruncated"], false);
    assert_json_keys(
        &show["task"],
        &[
            "activityCount",
            "archivedAtMs",
            "blockedBy",
            "cancelReason",
            "cancelState",
            "claimReleasedAtMs",
            "claimedAtMs",
            "claimedWorkerId",
            "controlAvailable",
            "createdAtMs",
            "createdByWorkerId",
            "deliverable",
            "depth",
            "executorKind",
            "finishedAtMs",
            "id",
            "lastRejectedRequestId",
            "ownerWorkerId",
            "rootTaskId",
            "rounds",
            "run",
            "slotId",
            "status",
            "subtree",
            "task",
            "terminalAtMs",
            "updatedAtMs",
            "workerOnline",
        ],
        "show.task",
    );
    assert_json_keys(
        &show["task"]["task"],
        &[
            "clientRef",
            "dependencies",
            "execution",
            "expectedOutput",
            "externalReferences",
            "input",
            "metadata",
            "parentTaskId",
            "prompt",
            "routing",
            "sourceTaskId",
            "spaceId",
            "tags",
            "title",
        ],
        "show.task.task",
    );
    assert_json_keys(
        &show["task"]["deliverable"],
        &["artifacts", "links", "result"],
        "show.task.deliverable",
    );
    assert_json_keys(
        &show["task"]["deliverable"]["result"],
        &["markdown", "recordedAtMs", "sha256"],
        "show.task.deliverable.result",
    );
    assert_eq!(show["task"]["claimedWorkerId"], "0000000000000000");
    assert_eq!(show["task"]["deliverable"]["result"]["sha256"], "abc123");

    let _ = ok(
        &[
            "update",
            "R1DX502S605EFK24",
            "--depends-on",
            "VDEF9MW1430B91M0",
            "--idempotency-key",
            "u1",
        ],
        &url,
    )
    .await;
    let update = hub.all().pop().unwrap();
    assert_eq!(update.method, "PATCH");
    assert_eq!(update.path, "/v1/tasks/R1DX502S605EFK24");
    assert_eq!(
        update.body["dependencies"],
        json!([{"taskId":"VDEF9MW1430B91M0","condition":"finished"}])
    );

    // `--expected-version` is gone.
    let (code, _, err) = ok_err(
        &["update", "R1DX502S605EFK24", "--expected-version", "3"],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--expected-version"), "{err}");

    let file = temp_json("submit-file", r#"{"title":"From file","prompt":"Do it"}"#);
    let _ = ok(
        &[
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
        &["submit", "--title", "T", "--prompt", "P"],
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
async fn cancel_and_take_retain_the_idempotency_key_for_uncertain_failures() {
    let hub = Hub::default();
    let task = "R1DX502S605EFK24";
    hub.scripted_server_errors
        .lock()
        .unwrap()
        .insert(format!("POST /v1/tasks/{task}/cancel"), 1);
    hub.scripted_server_errors
        .lock()
        .unwrap()
        .insert(format!("POST /v1/tasks/{task}/owner"), 1);
    let url = start(hub.clone()).await;

    let (code, _, err) = ok_err(&["cancel", task, "--reason", "stop"], &url).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    let key = hub.all().pop().unwrap().key.expect("cancel sends a key");
    assert!(
        err.contains(&format!("retry with --idempotency-key {key}")),
        "an ambiguous cancel must report the exact key it used: {err}"
    );

    let (code, _, err) = ok_err(&["take", task, "--idempotency-key", "take-key"], &url).await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(
        err.contains("retry with --idempotency-key take-key"),
        "an ambiguous take must keep its idempotency key: {err}"
    );
    assert_eq!(hub.all().pop().unwrap().key.as_deref(), Some("take-key"));
}

#[tokio::test]
async fn cancel_and_take_write_without_a_version_fetch() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let _ = ok(
        &["cancel", "R1DX502S605EFK24", "--reason", "no longer needed"],
        &url,
    )
    .await;
    let requests = hub.all();
    assert_eq!(requests.len(), 1, "cancel no longer pre-reads the Task");
    assert_eq!(requests[0].path, "/v1/tasks/R1DX502S605EFK24/cancel");
    assert_eq!(requests[0].body["reason"], "no longer needed");
    assert!(
        requests[0]
            .key
            .as_deref()
            .is_some_and(|key| key.starts_with("myrlet-")),
        "a generated key is sent"
    );

    let (human, _) = ok(
        &["take", "R1DX502S605EFK24", "--idempotency-key", "t1"],
        &url,
    )
    .await;
    assert!(human.contains("Owner: 0000000000000000"), "{human}");
    let requests = hub.all();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[1].method, "POST");
    assert_eq!(requests[1].path, "/v1/tasks/R1DX502S605EFK24/owner");
    assert_eq!(requests[1].key.as_deref(), Some("t1"));
}

#[tokio::test]
async fn activity_reads_the_task_scoped_timeline() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(&["activity", "R1DX502S605EFK24"], &url).await;
    assert!(human.contains("Task: R1DX502S605EFK24"), "{human}");
    assert!(
        human.contains("[0] message assistant completed do the thing"),
        "{human}"
    );
    assert!(
        human.contains("[1] toolCall completed Read error=unknown"),
        "a missing isError must not render as false: {human}"
    );
    assert_eq!(
        hub.all().pop().unwrap().path,
        "/v1/tasks/R1DX502S605EFK24/activity"
    );

    let (paged, _) = ok(
        &[
            "--json",
            "activity",
            "R1DX502S605EFK24",
            "--after",
            "4",
            "--limit",
            "10",
        ],
        &url,
    )
    .await;
    let paged: Value = serde_json::from_str(&paged).unwrap();
    assert_eq!(paged["nextSeq"], 2);
    assert_eq!(paged["items"][0]["kind"], "message");
    assert_eq!(
        hub.all().pop().unwrap().path,
        "/v1/tasks/R1DX502S605EFK24/activity?after=4&limit=10"
    );
}

#[tokio::test]
async fn rounds_list_and_show_one_round() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (human, _) = ok(&["rounds", "R1DX502S605EFK24", "--after", "1"], &url).await;
    assert!(human.contains("NUMBER | STATE"), "{human}");
    assert!(human.contains("nextAfter: none"), "{human}");
    assert_eq!(
        hub.all().pop().unwrap().path,
        "/v1/tasks/R1DX502S605EFK24/rounds?after=1"
    );

    let (raw, _) = ok(
        &["--json", "rounds", "R1DX502S605EFK24", "--limit", "5"],
        &url,
    )
    .await;
    let page: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(page["rounds"][1]["number"], 2);
    assert_eq!(page["rounds"][1]["endedAtMs"], Value::Null);
    assert_eq!(page["nextAfter"], 2);
    assert_eq!(
        hub.all().pop().unwrap().path,
        "/v1/tasks/R1DX502S605EFK24/rounds?limit=5"
    );

    let (human, _) = ok(&["show", "R1DX502S605EFK24", "--round", "1"], &url).await;
    assert!(human.contains("Round: 1"), "{human}");
    assert!(human.contains("State: idle"), "{human}");
    assert!(human.contains("  1 Build Worker [done]"), "{human}");
    assert!(human.contains("  # Round one"), "{human}");
    let (raw, _) = ok(
        &["--json", "show", "R1DX502S605EFK24", "--round", "2"],
        &url,
    )
    .await;
    let detail: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(detail["number"], 2);
    assert_eq!(detail["result"], Value::Null);
    assert_eq!(
        hub.all().pop().unwrap().path,
        "/v1/tasks/R1DX502S605EFK24/rounds/2"
    );

    // `--round` needs a Task target.
    let (code, _, err) = ok_err(&["show", "worker:0000000000000000", "--round", "1"], &url).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
}

#[tokio::test]
async fn retry_resubmits_the_source_definition_as_a_new_linked_task() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let (human, _) = ok(
        &["retry", "R1DX502S605EFK24", "--idempotency-key", "retry-1"],
        &url,
    )
    .await;
    assert!(human.contains("Status: queued"), "{human}");

    let requests = hub.all();
    assert_eq!(requests.len(), 2, "one read, one submit");
    assert_eq!(requests[0].method, "GET");
    assert_eq!(requests[0].path, "/v1/tasks/R1DX502S605EFK24");
    let submit = &requests[1];
    assert_eq!(submit.method, "POST");
    assert_eq!(submit.path, "/v1/tasks", "a retry uses the submit route");
    assert_eq!(submit.key.as_deref(), Some("retry-1"));
    assert_eq!(submit.body["title"], "Verify the build");
    assert_eq!(submit.body["sourceTaskId"], "R1DX502S605EFK24");
    assert!(submit.body["clientRef"].is_null());
    assert_eq!(
        submit.body["execution"]["preferredModel"], "model-1",
        "a retry preserves the source execution hints"
    );
    assert!(
        !requests
            .iter()
            .any(|request| request.path.ends_with("/cancel") || request.path.ends_with("/finish")),
        "a retry never cancels or replaces the source"
    );
}

#[tokio::test]
async fn spaces_manage_the_catalog_and_tasks_filter_by_space() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (raw, _) = ok(&["--json", "list", "spaces"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["spaces"][0]["id"], "general");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert_eq!(recorded.path, "/v1/spaces");

    let (raw, _) = ok(
        &["--json", "create", "space:ops", "--name", "Operations"],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "ops");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/spaces");
    assert_eq!(recorded.body["id"], "ops");
    assert_eq!(recorded.body["name"], "Operations");

    let (raw, _) = ok(&["--json", "show", "space:ops"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "ops");

    let (raw, _) = ok(
        &["--json", "update", "space:ops", "--name", "Build Ops"],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["id"], "ops");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PATCH");
    assert_eq!(recorded.path, "/v1/spaces/ops");
    assert_eq!(recorded.body["name"], "Build Ops");

    let (raw, _) = ok(&["--json", "delete", "space:ops"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["removed"], true);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, "/v1/spaces/ops");
}

#[tokio::test]
async fn space_grants_and_idle_dependencies_use_the_cli() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    let (raw, _) = ok(
        &[
            "--json",
            "update",
            "space:ops",
            "--grant-worker",
            "0000000000000000",
            "--access",
            "read",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["level"], "read");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PUT");
    assert_eq!(recorded.path, "/v1/spaces/ops/grants/0000000000000000");
    assert_eq!(recorded.body, json!({ "level": "read" }));

    let (raw, _) = ok(&["--json", "show", "space:ops", "--grants"], &url).await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["spaceId"], "ops");
    assert_eq!(value["grants"][0]["level"], "read");
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "GET");
    assert_eq!(recorded.path, "/v1/spaces/ops/grants");

    let (raw, _) = ok(
        &[
            "--json",
            "update",
            "space:ops",
            "--revoke-worker",
            "0000000000000000",
        ],
        &url,
    )
    .await;
    let value: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(value["removed"], true);
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "DELETE");
    assert_eq!(recorded.path, "/v1/spaces/ops/grants/0000000000000000");

    let _ = ok(
        &[
            "submit",
            "--title",
            "With dependencies",
            "--prompt",
            "p",
            "--depends-on",
            "R1DX502S605EFK24",
            "--depends-on-idle",
            "VDEF9MW1430B91M0",
            "--idempotency-key",
            "dep-submit",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.path, "/v1/tasks");
    assert_eq!(
        recorded.body["dependencies"],
        json!([
            { "taskId": "R1DX502S605EFK24", "condition": "finished" },
            { "taskId": "VDEF9MW1430B91M0", "condition": "idle" }
        ])
    );

    let _ = ok(
        &[
            "update",
            "R1DX502S605EFK24",
            "--depends-on-idle",
            "VDEF9MW1430B91M0",
            "--idempotency-key",
            "dep-update",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PATCH");
    assert_eq!(
        recorded.body["dependencies"],
        json!([{ "taskId": "VDEF9MW1430B91M0", "condition": "idle" }])
    );
}

#[tokio::test]
async fn priority_flag_is_sent_on_submit_create_and_update_and_displayed() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;

    // submit sends an explicit priority and omits the default.
    let _ = ok(
        &[
            "submit",
            "--title",
            "Urgent",
            "--prompt",
            "P",
            "--priority",
            "high",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "POST");
    assert_eq!(recorded.body["priority"], "high");
    let _ = ok(&["submit", "--title", "Plain", "--prompt", "P"], &url).await;
    let recorded = hub.all().pop().unwrap();
    assert!(
        recorded.body.get("priority").is_none(),
        "{:?}",
        recorded.body
    );

    // --file plus --priority overrides the file definition.
    let file = temp_json("priority-submit", r#"{"title":"From file","prompt":"P"}"#);
    let _ = ok(
        &[
            "submit",
            "--file",
            file.path().to_str().unwrap(),
            "--priority",
            "low",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.body["priority"], "low");

    // create task sends the draft priority.
    let _ = ok(
        &["create", "task", "--title", "Draft", "--priority", "high"],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.path, "/v1/tasks/drafts");
    assert_eq!(recorded.body["priority"], "high");

    // update sends a partial patch with the priority.
    let _ = ok(
        &[
            "update",
            "R1DX502S605EFK24",
            "--priority",
            "low",
            "--idempotency-key",
            "prio-patch",
        ],
        &url,
    )
    .await;
    let recorded = hub.all().pop().unwrap();
    assert_eq!(recorded.method, "PATCH");
    assert_eq!(recorded.body["priority"], "low");

    // An unknown value is a usage error and sends nothing.
    let before = hub.all().len();
    let (code, _, err) = ok_err(
        &[
            "submit",
            "--title",
            "T",
            "--prompt",
            "P",
            "--priority",
            "urgent",
        ],
        &url,
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--priority"), "{err}");
    assert_eq!(hub.all().len(), before);

    // list and show display the priority.
    let (list, _) = ok(&["list", "tasks"], &url).await;
    assert!(list.contains("PRIORITY"), "{list}");
    let (show, _) = ok(&["show", "R1DX502S605EFK24"], &url).await;
    assert!(show.contains("Priority: normal"), "{show}");
}
