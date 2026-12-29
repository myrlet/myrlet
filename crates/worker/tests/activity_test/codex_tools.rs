//! Codex tool result, failure visibility, progress, completion-only and late-event coverage.

use execution::HarnessKind;
use protocol as p;
use serde_json::json;

use super::support::{parse, stream};

// --- Codex tool results, failure visibility, progress and late events -----------------

#[test]
fn codex_tool_statuses_distinguish_declined_unknown_failed_and_completed() {
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        // Normal command success: completed plus exit code 0.
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"cmd_ok","type":"commandExecution","command":"true",
                "status":"completed","exitCode":0,"aggregatedOutput":"ok\n","durationMs":4}}}),
        // Failed command without an exitCode must still be an error.
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"cmd_failed","type":"commandExecution","command":"false",
                "status":"failed","exitCode":null,"aggregatedOutput":null,"durationMs":2}}}),
        // A completed status alone is not success when the command has no exit code.
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"cmd_unknown","type":"commandExecution","command":"maybe",
                "status":"completed","exitCode":null}}}),
        // Declined is a terminal non-success, not an unknown completion.
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"cmd_declined","type":"commandExecution","command":"rm",
                "status":"declined","exitCode":null}}}),
        // Missing status and exit code stays unknown while still terminal.
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"cmd_no_status","type":"commandExecution","command":"maybe"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"file_failed","type":"fileChange","status":"failed",
                "changes":[{"path":"/work/a.txt","kind":{"type":"update","move_path":null},
                    "diff":"@@ secret diff @@"}]}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"file_declined","type":"fileChange","status":"declined",
                "changes":[{"path":"/work/b.txt","kind":{"type":"delete","move_path":null},
                    "diff":"secret"}]}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"file_ok","type":"fileChange","status":"completed",
                "changes":[{"path":"/work/c.txt","kind":{"type":"add","move_path":null},
                    "diff":"+secret"}]}}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));

    let tool = |id: &str| {
        events
            .iter()
            .find_map(|event| match &event.data {
                p::ActivityData::ToolCall(data) if event.source_id.as_deref() == Some(id) => {
                    Some(data)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("tool event {id}"))
    };

    let ok = tool("cmd_ok");
    assert_eq!(ok.status, p::ActivityStatus::Completed);
    assert_eq!(ok.is_error, Some(false));
    assert_eq!(ok.output.as_deref(), Some("ok\n"));
    assert_eq!(ok.duration_ms, Some(4));

    let failed = tool("cmd_failed");
    assert_eq!(failed.status, p::ActivityStatus::Completed);
    assert_eq!(failed.is_error, Some(true));

    let unknown = tool("cmd_unknown");
    assert_eq!(unknown.status, p::ActivityStatus::Completed);
    assert_eq!(unknown.is_error, None);

    let declined = tool("cmd_declined");
    assert_eq!(declined.status, p::ActivityStatus::Completed);
    assert_eq!(declined.is_error, Some(true));

    assert_eq!(tool("cmd_no_status").is_error, None);

    let file_failed = tool("file_failed");
    assert_eq!(file_failed.status, p::ActivityStatus::Completed);
    assert_eq!(file_failed.is_error, Some(true));
    assert_eq!(tool("file_declined").is_error, Some(true));
    let file_ok = tool("file_ok");
    assert_eq!(file_ok.status, p::ActivityStatus::Completed);
    assert_eq!(file_ok.is_error, Some(false));
}

#[test]
fn codex_file_change_keeps_only_safe_paths_and_operations_without_patch_bodies() {
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/started","params":{"threadId":"th","turnId":"tu",
        "item":{"id":"f1","type":"fileChange","status":"inProgress",
            "changes":[
                {"path":"/work/notes.txt",
                 "kind":{"type":"update","move_path":"/work/moved.txt"},
                 "diff":"@@ -1 +1 @@\n-secret-old-body\n+secret-new-body\n"},
                {"path":"/work/new.txt","kind":{"type":"add","move_path":null},
                 "diff":"+secret-add-body"}
            ]}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
        "item":{"id":"f1","type":"fileChange","status":"completed",
            "changes":[
                {"path":"/work/notes.txt",
                 "kind":{"type":"update","move_path":"/work/moved.txt"},
                 "diff":"@@ -1 +1 @@\n-secret-old-body\n+secret-new-body\n"},
                {"path":"/work/new.txt","kind":{"type":"add","move_path":null},
                 "diff":"+secret-add-body"}
            ]}}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    let tools: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) if data.name == "fileChange" => Some(data),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 2, "started and completed file change");
    for data in tools {
        let input = data.input.as_ref().expect("safe file change input");
        assert_eq!(input["changes"][0]["path"], "/work/notes.txt");
        assert_eq!(input["changes"][0]["operation"], "update");
        assert_eq!(input["changes"][1]["path"], "/work/new.txt");
        assert_eq!(input["changes"][1]["operation"], "add");
        let serialized = serde_json::to_string(input).unwrap();
        for forbidden in [
            "secret-old-body",
            "secret-new-body",
            "secret-add-body",
            "diff",
            "move_path",
            "moved.txt",
        ] {
            assert!(
                !serialized.contains(forbidden),
                "file change input leaked {forbidden}: {serialized}"
            );
        }
    }
}

#[test]
fn codex_mcp_preserves_bounded_display_safe_result_content_and_failure() {
    let oversized = format!("{}tail", "x".repeat(70 * 1024));
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"m1","type":"mcpToolCall","server":"srv","tool":"read",
                "status":"completed","arguments":{"query":"visible"},
                "result":{"content":[
                    {"type":"text","text":"safe display text"},
                    {"type":"image","data":"base64-secret-image"},
                    {"type":"resource","resource":{"uri":"file:///secret","blob":"blob-secret"}}
                ],"structuredContent":{"hidden":"structured-secret"},"_meta":{"token":"meta-secret"}},
                "error":null,"durationMs":12}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"m2","type":"mcpToolCall","server":"srv","tool":"write",
                "status":"failed","arguments":{},"result":null,
                "error":{"message":"permission denied"}}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"m3","type":"mcpToolCall","server":"srv","tool":"big",
                "status":"completed","arguments":{},
                "result":{"content":[{"type":"text","text":oversized}]},
                "error":null}}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    let tool = |id: &str| {
        events
            .iter()
            .find_map(|event| match &event.data {
                p::ActivityData::ToolCall(data) if event.source_id.as_deref() == Some(id) => {
                    Some(data)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("tool event {id}"))
    };

    let ok = tool("m1");
    assert_eq!(ok.name, "srv/read");
    assert_eq!(ok.status, p::ActivityStatus::Completed);
    assert_eq!(ok.is_error, Some(false));
    assert_eq!(ok.output.as_deref(), Some("safe display text"));
    assert_eq!(ok.duration_ms, Some(12));
    let serialized = serde_json::to_string(ok).unwrap();
    for forbidden in [
        "base64-secret-image",
        "blob-secret",
        "structured-secret",
        "meta-secret",
    ] {
        assert!(
            !serialized.contains(forbidden),
            "MCP tool result leaked {forbidden}: {serialized}"
        );
    }

    let failed = tool("m2");
    assert_eq!(failed.status, p::ActivityStatus::Completed);
    assert_eq!(failed.is_error, Some(true));
    assert_eq!(failed.output.as_deref(), Some("permission denied"));

    let large = tool("m3");
    let bounded = large.output.as_deref().expect("bounded output");
    assert!(
        bounded.len() <= protocol::MAX_TOOL_OUTPUT_PREVIEW_BYTES,
        "{} bytes",
        bounded.len()
    );
    assert!(bounded.contains("\n... [truncated "), "{bounded:?}");
    assert!(bounded.ends_with("tail"), "{bounded:?}");
    assert_eq!(large.truncated, Some(true));
    assert_eq!(large.original_bytes, Some((70 * 1024 + 4) as u64));
}

#[test]
fn codex_mcp_standard_result_is_error_marks_failure_and_keeps_bounded_text() {
    let oversized = format!("MCP tool failed: {}", "e".repeat(70 * 1024));
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"m_err","type":"mcpToolCall","server":"srv","tool":"fail",
                "status":"completed","arguments":{},
                "result":{"isError":true,"content":[
                    {"type":"text","text":"MCP tool failed: denied"},
                    {"type":"text","text":oversized}
                ]},
                "error":null,"durationMs":9}}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    let tool = events
        .iter()
        .find_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) if event.source_id.as_deref() == Some("m_err") => {
                Some(data)
            }
            _ => None,
        })
        .expect("MCP tool event");
    assert_eq!(tool.status, p::ActivityStatus::Completed);
    assert_eq!(tool.is_error, Some(true));
    let output = tool.output.as_deref().expect("bounded error text");
    assert!(
        output.starts_with("MCP tool failed: denied\nMCP tool failed: "),
        "{output:?}"
    );
    assert!(
        output.len() <= protocol::MAX_TOOL_OUTPUT_PREVIEW_BYTES,
        "{} bytes",
        output.len()
    );
    assert!(output.contains("\n... [truncated "), "{output:?}");
    assert!(output.ends_with('e'), "{output:?}");
    assert_eq!(tool.truncated, Some(true));
    assert!(tool.original_bytes.is_some_and(|bytes| bytes > 70 * 1024));
    assert_eq!(tool.duration_ms, Some(9));
}

#[test]
fn codex_mcp_progress_survives_completion_and_late_events_do_not_downgrade() {
    let mut parser = execution::ActivityParser::new(execution::HarnessKind::Codex);
    let started = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/started","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"p1","type":"mcpToolCall","server":"srv","tool":"long",
                "status":"inProgress","arguments":{"x":1},"result":null,"error":null}}}),
    ];
    for line in started {
        let _ = parser.push_line(&line.to_string());
    }
    let progress = parser.push_line(
        &json!({"method":"item/mcpToolCall/progress","params":{"threadId":"th","turnId":"tu",
            "itemId":"p1","message":"halfway"}})
        .to_string(),
    );
    assert_eq!(progress.len(), 1);
    match &progress[0].data {
        p::ActivityData::ToolCall(data) => {
            assert_eq!(data.status, p::ActivityStatus::Running);
            assert_eq!(data.progress.as_deref(), Some("halfway"));
            assert_eq!(data.input.as_ref().unwrap()["x"], 1);
        }
        other => panic!("unexpected progress payload: {other:?}"),
    }

    let completed = parser.push_line(
        &json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"p1","type":"mcpToolCall","server":"srv","tool":"long",
                "status":"completed","arguments":{"x":1},
                "result":{"content":[{"type":"text","text":"done"}]},"error":null}}})
        .to_string(),
    );
    assert_eq!(completed.len(), 1);
    match &completed[0].data {
        p::ActivityData::ToolCall(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.progress.as_deref(), Some("halfway"));
            assert_eq!(data.output.as_deref(), Some("done"));
        }
        other => panic!("unexpected completion payload: {other:?}"),
    }

    // Late progress and a late start for the terminal item must not downgrade it.
    let late_progress = parser.push_line(
        &json!({"method":"item/mcpToolCall/progress","params":{"threadId":"th","turnId":"tu",
            "itemId":"p1","message":"late"}})
        .to_string(),
    );
    assert!(late_progress.is_empty(), "{late_progress:?}");
    let late_start = parser.push_line(
        &json!({"method":"item/started","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"p1","type":"mcpToolCall","server":"srv","tool":"long",
                "status":"inProgress","arguments":{"x":1},"result":null,"error":null}}})
        .to_string(),
    );
    assert!(late_start.is_empty(), "{late_start:?}");
}

#[test]
fn codex_completion_only_progress_and_foreign_thread_events_are_isolated() {
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        // Completion-only MCP item: no started event, no local progress yet.
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"only","type":"mcpToolCall","server":"srv","tool":"once",
                "status":"completed","arguments":{},
                "result":{"content":[{"type":"text","text":"complete"}]},"error":null}}}),
        // Progress for that already-terminal item is late; no running downgrade.
        json!({"method":"item/mcpToolCall/progress","params":{"threadId":"th","turnId":"tu",
            "itemId":"only","message":"late"}}),
        // Another thread's tool events and progress never enter this thread's Activity.
        json!({"method":"item/started","params":{"threadId":"other","turnId":"tu2",
            "item":{"id":"foreign","type":"commandExecution","command":"secret",
                "status":"inProgress","exitCode":null}}}),
        json!({"method":"item/mcpToolCall/progress","params":{"threadId":"other","turnId":"tu2",
            "itemId":"foreign","message":"foreign progress"}}),
        json!({"method":"item/completed","params":{"threadId":"other","turnId":"tu2",
            "item":{"id":"foreign","type":"commandExecution","command":"secret",
                "status":"failed","exitCode":null}}}),
    ];
    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    let tools: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) => Some((event.source_id.as_deref(), data)),
            _ => None,
        })
        .collect();
    assert_eq!(tools.len(), 1, "only this thread's completion: {tools:?}");
    assert_eq!(tools[0].0, Some("only"));
    assert_eq!(tools[0].1.status, p::ActivityStatus::Completed);
    assert_eq!(tools[0].1.output.as_deref(), Some("complete"));
    assert_eq!(tools[0].1.is_error, Some(false));
    assert!(
        events
            .iter()
            .all(|event| event.source_id.as_deref() != Some("foreign")),
        "foreign thread item leaked into Activity"
    );
}

#[test]
fn codex_tool_duration_falls_back_to_start_and_completion_timestamps() {
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/started","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"cmd_t","type":"commandExecution","command":"sleep",
                "status":"inProgress","startedAtMs":1000}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"cmd_t","type":"commandExecution","command":"sleep",
                "status":"completed","exitCode":0,"completedAtMs":1250}}}),
    ];
    let (events, _) = parse(HarnessKind::Codex, &stream(&records));
    let completed = events
        .iter()
        .find_map(|event| match &event.data {
            p::ActivityData::ToolCall(data) if data.status == p::ActivityStatus::Completed => {
                Some(data)
            }
            _ => None,
        })
        .expect("completed command");
    assert_eq!(completed.duration_ms, Some(250));
}

#[test]
fn codex_tool_correlation_window_evicts_oldest_and_pins_active_tools() {
    const WINDOW: usize = 256;
    let mut records = vec![
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/started","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"active","type":"mcpToolCall","server":"srv","tool":"long",
                "status":"inProgress","arguments":{"x":1},"result":null,"error":null}}}),
    ];
    for index in 0..=WINDOW {
        records.push(
            json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":format!("t{index}"),"type":"commandExecution","command":"true",
                "status":"completed","exitCode":0,"aggregatedOutput":"ok"}}}),
        );
    }
    // t0 is evicted after 257 completions. Late correlation-only observations must not reopen
    // it, and a completion-only tool past the full window must not recreate a row.
    records.push(
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
        "item":{"id":"t0","type":"commandExecution","command":"true",
            "status":"completed","exitCode":0,"aggregatedOutput":"late"}}}),
    );
    records.push(
        json!({"method":"item/mcpToolCall/progress","params":{"threadId":"th","turnId":"tu",
        "itemId":"t0","message":"late"}}),
    );
    records.push(
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
        "item":{"id":"orphan-at-cap","type":"mcpToolCall","server":"srv","tool":"once",
            "status":"completed","arguments":{},
            "result":{"content":[{"type":"text","text":"late"}]},"error":null}}}),
    );
    // New starts remain observable, and the active tool stays pinned across the full window.
    records.push(
        json!({"method":"item/started","params":{"threadId":"th","turnId":"tu",
        "item":{"id":"fresh","type":"commandExecution","command":"echo fresh",
            "status":"inProgress","exitCode":null}}}),
    );
    records.push(
        json!({"method":"item/mcpToolCall/progress","params":{"threadId":"th","turnId":"tu",
        "itemId":"active","message":"still running"}}),
    );
    records.push(
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
        "item":{"id":"active","type":"mcpToolCall","server":"srv","tool":"long",
            "status":"completed","arguments":{"x":1},
            "result":{"content":[{"type":"text","text":"done"}]},"error":null}}}),
    );

    let (events, _) = parse(execution::HarnessKind::Codex, &stream(&records));
    let tools_for = |id: &str| {
        events
            .iter()
            .filter_map(|event| match &event.data {
                p::ActivityData::ToolCall(data) if event.source_id.as_deref() == Some(id) => {
                    Some(data)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let evicted = tools_for("t0");
    assert_eq!(evicted.len(), 1, "evicted terminal tool was reopened");
    assert_eq!(evicted[0].output.as_deref(), Some("ok"));
    assert!(
        tools_for("orphan-at-cap").is_empty(),
        "a completion-only tool past the window must not create a row"
    );
    let fresh = tools_for("fresh");
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].status, p::ActivityStatus::Running);

    let active = tools_for("active");
    assert_eq!(
        active.len(),
        3,
        "the pinned active tool keeps start, progress and completion"
    );
    assert_eq!(active[1].progress.as_deref(), Some("still running"));
    assert_eq!(active[2].status, p::ActivityStatus::Completed);
    assert_eq!(active[2].output.as_deref(), Some("done"));
}
