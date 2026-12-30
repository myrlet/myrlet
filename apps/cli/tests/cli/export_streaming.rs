//! Streaming Space export: exact reference bytes and incremental temp-file writes.

use std::path::Path;

use crate::support::*;

const GOLDEN_JSONL: &str = include_str!("../fixtures/export/space.jsonl");
const GOLDEN_MARKDOWN: &str = include_str!("../fixtures/export/space.md");

fn chat_message(id: &str, created_at_ms: i64, markdown: &str) -> Value {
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
}

fn streaming_hub() -> Hub {
    let hub = Hub::default();
    *hub.fleet_tasks.lock().unwrap() = Some(vec![
        fleet_task_summary("R1DX502S605EFK24", "running", false, 2, 2),
        fleet_task_summary("H0JDJ76PRKWAXKWK", "finished", false, 2, 2),
        fleet_task_summary("VDEF9MW1430B91M0", "cancelled", false, 2, 2),
    ]);
    *hub.fleet_page_size.lock().unwrap() = Some(2);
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
    let mut read = chat_message("msg_00000000000000000000000000000003", 300, "third");
    let mut unread = chat_message("msg_00000000000000000000000000000002", 200, "second");
    read["inInbox"] = json!(true);
    unread["inInbox"] = json!(true);
    *hub.chat_messages.lock().unwrap() = Some(vec![
        read.clone(),
        unread.clone(),
        chat_message("msg_00000000000000000000000000000001", 100, "first"),
    ]);
    read["readAtMs"] = json!(400);
    unread["markdown"] = json!("private inbox payload");
    hub.inbox_messages.lock().unwrap().extend([read, unread]);
    *hub.chat_page_size.lock().unwrap() = Some(2);
    hub.inbox_summary.lock().unwrap().extend([
        json!({"taskId": "R1DX502S605EFK24", "pendingDecisionCount": 2, "unreadNoticeCount": 1}),
        json!({"taskId": "ZZZZZZZZZZZZZZZZ", "pendingDecisionCount": 9, "unreadNoticeCount": 9}),
        json!({"taskId": "H0JDJ76PRKWAXKWK", "pendingDecisionCount": 0, "unreadNoticeCount": 3}),
    ]);
    hub
}

fn normalize_jsonl(content: &str) -> String {
    let header = content.lines().next().expect("header line");
    let header: Value = serde_json::from_str(header).expect("header JSON");
    let exported = header["exportedAtMs"].as_i64().expect("exportedAtMs");
    content.replacen(
        &format!("\"exportedAtMs\":{exported}"),
        "\"exportedAtMs\":0",
        1,
    )
}

fn normalize_markdown(content: &str) -> String {
    let mut normalized = String::with_capacity(content.len());
    let mut replaced = false;
    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("- Exported at (ms): ") {
            assert!(rest.parse::<i64>().is_ok(), "timestamp: {rest}");
            normalized.push_str("- Exported at (ms): 0");
            replaced = true;
        } else {
            normalized.push_str(line);
        }
        normalized.push('\n');
    }
    assert!(replaced, "missing exported timestamp");
    normalized
}

fn temp_entries(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(".myrlet-export-"))
        .collect()
}

async fn run_export(hub: &Hub, format: &str, output: &Path) -> (ExitCode, String, String) {
    run_export_with_since(hub, format, output, None).await
}

async fn run_export_with_since(
    hub: &Hub,
    format: &str,
    output: &Path,
    since: Option<i64>,
) -> (ExitCode, String, String) {
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let mut args = vec![
        "--json",
        "export",
        "--space",
        "general",
        "--output",
        output.to_str().unwrap(),
    ];
    if format == "markdown" {
        args.extend(["--format", "markdown"]);
    }
    let since = since.map(|since| since.to_string());
    if let Some(since) = since.as_deref() {
        args.extend(["--since", since]);
    }
    run_with_home(&args, &url, Some("admin-token"), home.path()).await
}

#[tokio::test]
async fn export_jsonl_matches_the_reference_format_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("space.jsonl");
    let (code, stdout, stderr) = run_export(&streaming_hub(), "jsonl", &out).await;
    assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
    let content = std::fs::read_to_string(&out).unwrap();
    assert_eq!(normalize_jsonl(&content), GOLDEN_JSONL);
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["tasks"], 3);
    assert_eq!(receipt["rounds"], 6);
    assert_eq!(receipt["links"], 3);
    assert_eq!(receipt["spaceChatMessages"], 3);
    assert_eq!(receipt["inboxSummaries"], 2);
    assert!(temp_entries(dir.path()).is_empty());
}

#[tokio::test]
async fn export_markdown_matches_the_reference_format_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let out = dir.path().join("space.md");
    let (code, stdout, stderr) = run_export(&streaming_hub(), "markdown", &out).await;
    assert_eq!(code, ExitCode::SUCCESS, "{stderr}");
    let content = std::fs::read_to_string(&out).unwrap();
    assert_eq!(normalize_markdown(&content), GOLDEN_MARKDOWN);
    let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
    assert_eq!(receipt["tasks"], 3);
    assert_eq!(receipt["rounds"], 6);
    assert_eq!(receipt["links"], 3);
    assert_eq!(receipt["spaceChatMessages"], 3);
    assert_eq!(receipt["inboxSummaries"], 2);
    assert!(temp_entries(dir.path()).is_empty());
}

#[tokio::test]
async fn large_export_streams_to_temp_file_before_all_pages_are_fetched() {
    for (format, golden) in [("jsonl", GOLDEN_JSONL), ("markdown", GOLDEN_MARKDOWN)] {
        let dir = tempfile::tempdir().unwrap();
        let observed = Arc::new(Mutex::new(false));
        let hub = streaming_hub();
        *hub.export_write_probe.lock().unwrap() = Some(ExportWriteProbe {
            directory: dir.path().to_path_buf(),
            observed: Arc::clone(&observed),
        });
        let out = dir.path().join(format!("space.{format}"));
        let (code, _stdout, stderr) = run_export(&hub, format, &out).await;
        assert_eq!(code, ExitCode::SUCCESS, "{format}: {stderr}");
        assert!(
            *observed.lock().unwrap(),
            "{format}: exported output was not written incrementally before the next Hub page"
        );
        let content = std::fs::read_to_string(&out).unwrap();
        let normalized = if format == "jsonl" {
            normalize_jsonl(&content)
        } else {
            normalize_markdown(&content)
        };
        assert_eq!(
            normalized, golden,
            "{format}: streamed bytes differ from the reference format"
        );
        assert!(
            temp_entries(dir.path()).is_empty(),
            "{format}: temporary export files remain"
        );
    }
}

#[tokio::test]
async fn filtered_export_matches_reference_format_bytes_for_both_formats() {
    let expected_jsonl = GOLDEN_JSONL
        .replace("\"updatedAtMs\":20", "\"updatedAtMs\":250")
        .replace("\"sinceMs\":null", "\"sinceMs\":250")
        .replace(
            r#""spaceChat":1,"unknown":0"#,
            r#""spaceChat":0,"unknown":1"#,
        )
        .lines()
        .filter(|line| {
            !line.contains("\"markdown\":\"first\"") && !line.contains("\"markdown\":\"second\"")
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    let expected_markdown = GOLDEN_MARKDOWN
        .replace("- Since (ms): beginning", "- Since (ms): 250")
        .replace("- Updated at (ms): 20", "- Updated at (ms): 250")
        .replace("| 2 | 1 | 1 | 0 |", "| 2 | 1 | 0 | 1 |")
        .replace("Space Chat messages: 3", "Space Chat messages: 1")
        .replace(
            "- `msg_00000000000000000000000000000001` (task, 100): first\n\n- `msg_00000000000000000000000000000002` (task, 200): second\n\n",
            "",
        );

    for (format, expected) in [
        ("jsonl", expected_jsonl.as_str()),
        ("markdown", expected_markdown.as_str()),
    ] {
        let hub = streaming_hub();
        for task in hub.fleet_tasks.lock().unwrap().as_mut().unwrap() {
            task["updatedAtMs"] = json!(250);
        }
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join(format!("filtered.{format}"));
        let (code, stdout, stderr) = run_export_with_since(&hub, format, &out, Some(250)).await;
        assert_eq!(code, ExitCode::SUCCESS, "{format}: {stderr}");

        let receipt: Value = serde_json::from_str(stdout.trim()).unwrap();
        assert_eq!(receipt["format"], format);
        assert_eq!(receipt["tasks"], 3);
        assert_eq!(receipt["rounds"], 6);
        assert_eq!(receipt["links"], 3);
        assert_eq!(receipt["spaceChatMessages"], 1);
        assert_eq!(receipt["inboxSummaries"], 2);

        let content = std::fs::read_to_string(&out).unwrap();
        let normalized = if format == "jsonl" {
            normalize_jsonl(&content)
        } else {
            normalize_markdown(&content)
        };
        assert_eq!(
            normalized, expected,
            "{format}: --since must preserve the reference format bytes"
        );
        assert!(temp_entries(dir.path()).is_empty());
    }
}
