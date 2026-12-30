//! `myrlet export --space <id> --output <path>` JSONL/Markdown summaries.

use crate::support::*;

fn task_at(id: &str, space_id: &str, updated_at_ms: i64) -> Value {
    let mut task = fleet_task_summary(id, "running", false, 1, 1);
    task["spaceId"] = json!(space_id);
    task["updatedAtMs"] = json!(updated_at_ms);
    task
}

fn space_message(
    id: &str,
    space_id: &str,
    task_id: &str,
    created_at_ms: i64,
    markdown: &str,
) -> Value {
    json!({
        "id": id,
        "spaceId": space_id,
        "senderKind": "task",
        "senderWorkerId": "0000000000000000",
        "taskId": task_id,
        "markdown": markdown,
        "createdAtMs": created_at_ms,
        "mentions": [],
        "deliveries": [],
        "inInbox": false,
        "visibility": "space"
    })
}

fn jsonl_records(content: &str) -> Vec<Value> {
    content
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn configure_export_fixtures(hub: &Hub) {
    *hub.task_links.lock().unwrap() = Some(vec![json!({
        "id": "lnk_1",
        "title": "Pull request",
        "url": "https://example.test/pr/1",
    })]);
    *hub.round_usage.lock().unwrap() = Some(json!({
        "inputTokens": 1200,
        "outputTokens": 340,
        "cacheReadTokens": null,
        "cacheWriteTokens": null,
        "reasoningTokens": null,
    }));
    hub.inbox_summary.lock().unwrap().push(json!({
        "taskId": "R1DX502S605EFK24",
        "pendingDecisionCount": 2,
        "unreadNoticeCount": 1,
    }));
}

#[tokio::test]
async fn export_jsonl_contains_tasks_rounds_usage_links_chat_and_inbox_summary() {
    let hub = Hub::default();
    configure_export_fixtures(&hub);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("space.jsonl");

    let (code, stdout, err) = run_with_home(
        &[
            "--json",
            "export",
            "--space",
            "general",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["spaceId"], "general");
    assert_eq!(receipt["format"], "jsonl");
    assert_eq!(receipt["tasks"], 1);
    assert_eq!(receipt["rounds"], 2);
    assert_eq!(receipt["links"], 1);
    assert_eq!(receipt["spaceChatMessages"], 1);
    assert_eq!(receipt["inboxSummaries"], 1);

    let content = std::fs::read_to_string(&out).unwrap();
    let lines: Vec<Value> = content
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let types: Vec<&str> = lines
        .iter()
        .map(|line| line["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        types,
        vec![
            "header",
            "space",
            "task",
            "round",
            "round",
            "link",
            "spaceChatMessage",
            "inboxSummary"
        ]
    );
    assert_eq!(lines[0]["spaceId"], "general");
    assert_eq!(lines[0]["sinceMs"], Value::Null);
    assert_eq!(lines[1]["space"]["name"], "Operations");
    assert_eq!(lines[2]["task"]["id"], "R1DX502S605EFK24");
    assert_eq!(lines[2]["task"]["task"]["title"], "Verify the build");
    assert_eq!(lines[3]["round"]["number"], 1);
    assert_eq!(lines[3]["round"]["usage"]["inputTokens"], 1200);
    assert_eq!(lines[5]["link"]["url"], "https://example.test/pr/1");
    assert_eq!(lines[6]["message"]["markdown"], "hello @owner");
    assert_eq!(lines[7]["pendingDecisionCount"], 2);
    assert_eq!(lines[7]["unreadNoticeCount"], 1);
    assert!(content.contains("Verify the build"));
    assert!(!content.contains("admin-token"));
    assert!(!content.contains("tokenHash"));
    assert!(!content.contains("webAdminToken"));
}

#[tokio::test]
async fn export_markdown_renders_the_retrospective_summary() {
    let hub = Hub::default();
    configure_export_fixtures(&hub);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("space.md");

    let (code, stdout, err) = run_with_home(
        &[
            "--json",
            "export",
            "--space",
            "general",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["format"], "markdown");

    let content = std::fs::read_to_string(&out).unwrap();
    assert!(
        content.contains("# Space export: Operations (`general`)"),
        "{content}"
    );
    assert!(
        content.contains("### `R1DX502S605EFK24` — Verify the build"),
        "{content}"
    );
    assert!(
        content.contains("| Round | Started (ms) | Ended (ms) | Reason | Usage |"),
        "{content}"
    );
    assert!(content.contains("| 1 | 1000 | 2000 | idle |"), "{content}");
    assert!(
        content.contains("[Pull request](https://example.test/pr/1) (`lnk_1`)"),
        "{content}"
    );
    assert!(content.contains("hello @owner"), "{content}");
    assert!(
        content.contains("| `R1DX502S605EFK24` | 2 | 1 |"),
        "{content}"
    );
    assert!(!content.contains("admin-token"));
}

#[tokio::test]
async fn export_since_limits_tasks_rounds_and_space_chat() {
    let hub = Hub::default();
    configure_export_fixtures(&hub);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("recent.jsonl");

    let (code, stdout, err) = run_with_home(
        &[
            "--json",
            "export",
            "--space",
            "general",
            "--since",
            "1000",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["tasks"], 0);
    assert_eq!(receipt["rounds"], 0);
    assert_eq!(receipt["links"], 0);
    assert_eq!(receipt["spaceChatMessages"], 0);
    assert_eq!(receipt["inboxSummaries"], 0);
    let content = std::fs::read_to_string(&out).unwrap();
    let lines: Vec<Value> = content
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(lines.len(), 2, "only the header and space records");
    assert_eq!(lines[0]["sinceMs"], 1000);
    assert!(!content.contains("Verify the build"));
}

#[tokio::test]
async fn export_since_stops_paging_space_chat_after_reaching_older_messages() {
    let hub = Hub::default();
    let chat_message = |id: &str, created_at_ms: i64, markdown: &str| {
        json!({
            "id": id,
            "spaceId": "general",
            "senderKind": "task",
            "senderWorkerId": "0000000000000000",
            "taskId": "R1DX502S605EFK24",
            "markdown": markdown,
            "createdAtMs": created_at_ms,
            "mentions": [],
            "deliveries": [],
            "inInbox": false,
            "visibility": "space"
        })
    };
    *hub.chat_messages.lock().unwrap() = Some(vec![
        chat_message("msg_00000000000000000000000000000005", 500, "m500"),
        chat_message("msg_00000000000000000000000000000004", 400, "m400"),
        chat_message("msg_00000000000000000000000000000003", 300, "m300"),
        chat_message("msg_00000000000000000000000000000002", 200, "m200"),
        chat_message("msg_00000000000000000000000000000001", 100, "m100"),
    ]);
    *hub.chat_page_size.lock().unwrap() = Some(2);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("recent-chat.jsonl");

    let (code, stdout, err) = run_with_home(
        &[
            "--json",
            "export",
            "--space",
            "general",
            "--since",
            "250",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["spaceChatMessages"], 3);

    let content = std::fs::read_to_string(&out).unwrap();
    let messages: Vec<Value> = content
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["type"] == "spaceChatMessage")
        .map(|line| line["message"].clone())
        .collect();
    let markdowns: Vec<&str> = messages
        .iter()
        .map(|message| message["markdown"].as_str().unwrap())
        .collect();
    assert_eq!(markdowns, vec!["m300", "m400", "m500"]);

    let chat_requests: Vec<_> = hub
        .all()
        .into_iter()
        .filter(|request| request.path.split('?').next() == Some("/v1/spaces/general/messages"))
        .collect();
    assert_eq!(
        chat_requests.len(),
        2,
        "paging must stop before fetching the third page: {chat_requests:?}"
    );
}

#[tokio::test]
async fn export_pushes_filters_and_streams_round_pages() {
    let hub = Hub::default();
    configure_export_fixtures(&hub);
    *hub.round_items.lock().unwrap() = Some(vec![
        json!({
            "taskId": "R1DX502S605EFK24", "number": 1, "startedAtMs": 5,
            "endedAtMs": 6, "reason": "idle", "requestId": null,
            "usage": null, "completedSteps": 1, "knownSteps": 1, "hasResult": false
        }),
        json!({
            "taskId": "R1DX502S605EFK24", "number": 2, "startedAtMs": 1000,
            "endedAtMs": 1500, "reason": "idle", "requestId": null,
            "usage": null, "completedSteps": 1, "knownSteps": 1, "hasResult": true
        }),
        json!({
            "taskId": "R1DX502S605EFK24", "number": 3, "startedAtMs": 2000,
            "endedAtMs": null, "reason": null, "requestId": "req_3",
            "usage": null, "completedSteps": 0, "knownSteps": 1, "hasResult": false
        }),
    ]);
    *hub.round_page_size.lock().unwrap() = Some(1);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("filtered.jsonl");

    let (code, stdout, err) = run_with_home(
        &[
            "--json",
            "export",
            "--space",
            "general",
            "--since",
            "10",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["tasks"], 1);
    assert_eq!(receipt["rounds"], 2);

    let content = std::fs::read_to_string(&out).unwrap();
    let rounds: Vec<Value> = content
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|line| line["type"] == "round")
        .map(|line| line["round"].clone())
        .collect();
    assert_eq!(
        rounds
            .iter()
            .map(|round| round["number"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![2, 3]
    );

    let requests = hub.all();
    let round_requests: Vec<_> = requests
        .iter()
        .filter(|request| {
            request
                .path
                .starts_with("/v1/tasks/R1DX502S605EFK24/rounds?")
        })
        .collect();
    assert_eq!(round_requests.len(), 2, "{round_requests:?}");
    assert!(
        round_requests
            .iter()
            .all(|request| request.path.contains("sinceMs=10")),
        "{round_requests:?}"
    );
    assert!(
        round_requests
            .iter()
            .any(|request| request.path.contains("after=2")),
        "{round_requests:?}"
    );
    assert!(
        requests
            .iter()
            .any(|request| request.path == "/v1/inbox/summary?spaceId=general&limit=100"),
        "the export must page only the selected Space's Inbox summary: {requests:?}"
    );
}

#[tokio::test]
async fn export_refuses_to_overwrite_an_existing_output_and_honours_format_override() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("existing.jsonl");
    std::fs::write(&out, "keep").unwrap();
    let (code, _, err) = run_with_home(
        &[
            "export",
            "--space",
            "general",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::from(1u8), "{err}");
    assert!(err.contains("already exists"), "{err}");
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "keep");

    let out = dir.path().join("override.jsonl");
    let (code, _, err) = run_with_home(
        &[
            "export",
            "--space",
            "general",
            "--format",
            "markdown",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(std::fs::read_to_string(&out)
        .unwrap()
        .starts_with("# Space export:"));
}

#[tokio::test]
async fn export_space_scopes_task_chat_and_inbox_reads() {
    let hub = Hub::default();
    *hub.fleet_tasks.lock().unwrap() = Some(vec![
        task_at("R1DX502S605EFK24", "general", 20),
        task_at("H0JDJ76PRKWAXKWK", "ops", 20),
    ]);
    *hub.round_items.lock().unwrap() = Some(vec![json!({
        "taskId": "H0JDJ76PRKWAXKWK",
        "number": 1,
        "startedAtMs": 1000,
        "endedAtMs": 2000,
        "reason": "idle",
        "requestId": null,
        "usage": null,
        "completedSteps": 1,
        "knownSteps": 1,
        "hasResult": false
    })]);
    *hub.task_links.lock().unwrap() = Some(vec![json!({
        "id": "lnk_ops",
        "title": "Ops pull request",
        "url": "https://example.test/ops/1"
    })]);
    *hub.chat_messages.lock().unwrap() = Some(vec![
        space_message(
            "msg_00000000000000000000000000000002",
            "ops",
            "H0JDJ76PRKWAXKWK",
            200,
            "ops update",
        ),
        space_message(
            "msg_00000000000000000000000000000001",
            "general",
            "R1DX502S605EFK24",
            300,
            "general update",
        ),
    ]);
    hub.inbox_summary.lock().unwrap().extend([
        json!({"taskId": "H0JDJ76PRKWAXKWK", "pendingDecisionCount": 1, "unreadNoticeCount": 2}),
        json!({"taskId": "R1DX502S605EFK24", "pendingDecisionCount": 9, "unreadNoticeCount": 9}),
    ]);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("ops.jsonl");

    let (code, stdout, err) = run_with_home(
        &[
            "--json",
            "export",
            "--space",
            "ops",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["spaceId"], "ops");
    assert_eq!(receipt["tasks"], 1);
    assert_eq!(receipt["rounds"], 1);
    assert_eq!(receipt["links"], 1);
    assert_eq!(receipt["spaceChatMessages"], 1);
    assert_eq!(receipt["inboxSummaries"], 1);

    let content = std::fs::read_to_string(&out).unwrap();
    let records = jsonl_records(&content);
    assert_eq!(records[0]["spaceId"], "ops");
    assert_eq!(records[1]["space"]["id"], "ops");
    let task = records
        .iter()
        .find(|record| record["type"] == "task")
        .unwrap();
    assert_eq!(task["task"]["id"], "H0JDJ76PRKWAXKWK");
    assert_eq!(task["task"]["task"]["spaceId"], "ops");
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "round")
            .map(|record| record["taskId"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["H0JDJ76PRKWAXKWK"]
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "spaceChatMessage")
            .map(|record| record["message"]["markdown"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["ops update"]
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "inboxSummary")
            .map(|record| record["taskId"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["H0JDJ76PRKWAXKWK"]
    );
    assert!(!content.contains("general update"));
    assert!(!content.contains("R1DX502S605EFK24"));

    let requests = hub.all();
    assert!(requests
        .iter()
        .any(|request| request.path == "/v1/spaces/ops"));
    assert!(requests.iter().any(|request| {
        request.path.split('?').next() == Some("/v1/tasks") && request.path.contains("spaceId=ops")
    }));
    assert!(requests.iter().any(|request| {
        request
            .path
            .starts_with("/v1/tasks/H0JDJ76PRKWAXKWK/rounds?")
    }));
    assert!(requests
        .iter()
        .any(|request| { request.path.starts_with("/v1/spaces/ops/messages?") }));
    assert!(requests
        .iter()
        .any(|request| request.path == "/v1/inbox/summary?spaceId=ops&limit=100"));
    assert!(!requests
        .iter()
        .any(|request| request.path.contains("/spaces/general")));
    assert!(!requests
        .iter()
        .any(|request| request.path.starts_with("/v1/tasks/R1DX502S605EFK24")));
}

#[tokio::test]
async fn export_since_uses_inclusive_cutoffs_and_pages_past_old_tasks() {
    let hub = Hub::default();
    *hub.fleet_tasks.lock().unwrap() = Some(vec![
        task_at("AAAAAAAAAAAAAAAA", "general", 999),
        task_at("BBBBBBBBBBBBBBBB", "general", 1000),
    ]);
    *hub.fleet_page_size.lock().unwrap() = Some(1);
    *hub.round_items.lock().unwrap() = Some(vec![
        json!({
            "taskId": "BBBBBBBBBBBBBBBB", "number": 1, "startedAtMs": 999,
            "endedAtMs": 1000, "reason": "idle", "requestId": null,
            "usage": null, "completedSteps": 1, "knownSteps": 1, "hasResult": false
        }),
        json!({
            "taskId": "BBBBBBBBBBBBBBBB", "number": 2, "startedAtMs": 1000,
            "endedAtMs": 1500, "reason": "idle", "requestId": null,
            "usage": null, "completedSteps": 1, "knownSteps": 1, "hasResult": false
        }),
        json!({
            "taskId": "BBBBBBBBBBBBBBBB", "number": 3, "startedAtMs": 1001,
            "endedAtMs": null, "reason": null, "requestId": "req_3",
            "usage": null, "completedSteps": 0, "knownSteps": 1, "hasResult": false
        }),
    ]);
    *hub.round_page_size.lock().unwrap() = Some(1);
    *hub.chat_messages.lock().unwrap() = Some(vec![
        space_message(
            "msg_00000000000000000000000000000003",
            "general",
            "R1DX502S605EFK24",
            1001,
            "newest",
        ),
        space_message(
            "msg_00000000000000000000000000000002",
            "general",
            "R1DX502S605EFK24",
            1000,
            "at cutoff",
        ),
        space_message(
            "msg_00000000000000000000000000000001",
            "general",
            "R1DX502S605EFK24",
            999,
            "too old",
        ),
    ]);
    *hub.chat_page_size.lock().unwrap() = Some(2);
    *hub.task_links.lock().unwrap() = Some(vec![json!({
        "id": "lnk_boundary",
        "title": "Boundary link",
        "url": "https://example.test/boundary"
    })]);
    hub.inbox_summary.lock().unwrap().extend([
        json!({"taskId": "BBBBBBBBBBBBBBBB", "pendingDecisionCount": 2, "unreadNoticeCount": 1}),
        json!({"taskId": "AAAAAAAAAAAAAAAA", "pendingDecisionCount": 9, "unreadNoticeCount": 9}),
        json!({"taskId": "ZZZZZZZZZZZZZZZZ", "pendingDecisionCount": 8, "unreadNoticeCount": 8}),
    ]);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("since-boundary.jsonl");

    let (code, stdout, err) = run_with_home(
        &[
            "--json",
            "export",
            "--space",
            "general",
            "--since",
            "1000",
            "--output",
            out.to_str().unwrap(),
        ],
        &url,
        Some("admin-token"),
        home.path(),
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["tasks"], 1);
    assert_eq!(receipt["rounds"], 2);
    assert_eq!(receipt["links"], 1);
    assert_eq!(receipt["spaceChatMessages"], 2);
    assert_eq!(receipt["inboxSummaries"], 1);

    let content = std::fs::read_to_string(&out).unwrap();
    let records = jsonl_records(&content);
    assert_eq!(records[0]["sinceMs"], 1000);
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "task")
            .map(|record| record["task"]["id"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["BBBBBBBBBBBBBBBB"]
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "round")
            .map(|record| record["round"]["number"].as_u64().unwrap())
            .collect::<Vec<_>>(),
        vec![2, 3]
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "spaceChatMessage")
            .map(|record| record["message"]["markdown"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["at cutoff", "newest"]
    );
    assert_eq!(
        records
            .iter()
            .filter(|record| record["type"] == "inboxSummary")
            .map(|record| record["taskId"].as_str().unwrap())
            .collect::<Vec<_>>(),
        vec!["BBBBBBBBBBBBBBBB"]
    );

    let requests = hub.all();
    let task_requests: Vec<_> = requests
        .iter()
        .filter(|request| request.path.split('?').next() == Some("/v1/tasks"))
        .collect();
    assert_eq!(
        task_requests.len(),
        2,
        "task paging must continue past an older Task: {task_requests:?}"
    );
    assert!(task_requests
        .iter()
        .all(|request| request.path.contains("spaceId=general")));
    let round_requests: Vec<_> = requests
        .iter()
        .filter(|request| {
            request
                .path
                .starts_with("/v1/tasks/BBBBBBBBBBBBBBBB/rounds?")
        })
        .collect();
    assert_eq!(round_requests.len(), 2, "{round_requests:?}");
    assert!(round_requests
        .iter()
        .all(|request| request.path.contains("sinceMs=1000")));
    assert_eq!(
        requests
            .iter()
            .filter(|request| { request.path.starts_with("/v1/spaces/general/messages") })
            .count(),
        2,
        "Space Chat paging must stop after reaching the older message"
    );
}

#[tokio::test]
async fn export_rejects_negative_since_before_contacting_the_hub() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("negative.jsonl");
    let output = out.to_str().unwrap();

    let (code, stdout, err) = run(
        &[
            "export",
            "--space",
            "general",
            "--since=-1",
            "--output",
            output,
        ],
        Some(&url),
        Some("admin-token"),
    )
    .await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--since"), "{err}");
    assert!(stdout.is_empty(), "{stdout}");
    assert!(!out.exists());
    assert!(hub.all().is_empty());
}
