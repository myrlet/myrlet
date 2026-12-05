//! Harness stdout parsers: Claude Code, Codex, and Pi JSONL normalize into one activity
//! timeline plus run facts, and malformed input is skipped rather than fatal.

use myrlet_worker::HarnessKind;
use myrlet_worker::{Activity, ActivityParser, ActivityStatus, RunFacts, ToolCall, Usage};
use serde_json::json;

const CLAUDE: &str = include_str!("fixtures/activity/claude.jsonl");
const CODEX: &str = include_str!("fixtures/activity/codex.jsonl");
const PI: &str = include_str!("fixtures/activity/pi.jsonl");

fn parse(kind: HarnessKind, jsonl: &str) -> (Vec<Activity>, RunFacts) {
    let mut parser = ActivityParser::new(kind);
    let mut activities = Vec::new();
    for line in jsonl.lines() {
        activities.extend(parser.push_line(line));
    }
    activities.extend(parser.finish());
    (activities, parser.facts().clone())
}

fn running(key: &str, name: &str, input: serde_json::Value) -> Activity {
    Activity::ToolCall(ToolCall {
        key: key.to_owned(),
        name: name.to_owned(),
        input,
        output: None,
        is_error: None,
        status: ActivityStatus::Running,
    })
}

fn completed(
    key: &str,
    name: &str,
    input: serde_json::Value,
    output: &str,
    is_error: Option<bool>,
) -> Activity {
    Activity::ToolCall(ToolCall {
        key: key.to_owned(),
        name: name.to_owned(),
        input,
        output: Some(output.to_owned()),
        is_error,
        status: ActivityStatus::Completed,
    })
}

fn message(text: &str) -> Activity {
    Activity::Message {
        text: text.to_owned(),
    }
}

fn summary(text: &str) -> Activity {
    Activity::Summary {
        text: text.to_owned(),
    }
}

fn error(text: &str) -> Activity {
    Activity::Error {
        text: text.to_owned(),
    }
}

fn notification(text: &str) -> Activity {
    Activity::Notification {
        text: text.to_owned(),
    }
}

fn usage(
    input_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_read_tokens: Option<u64>,
    cache_write_tokens: Option<u64>,
    reasoning_tokens: Option<u64>,
) -> Usage {
    Usage {
        input_tokens,
        output_tokens,
        cache_read_tokens,
        cache_write_tokens,
        reasoning_tokens,
    }
}

#[test]
fn claude_stream_normalizes_into_messages_tool_calls_and_summary() {
    let (activities, facts) = parse(HarnessKind::Claude, CLAUDE);

    let bash_input = json!({ "command": "ls -la /work", "description": "List files" });
    let edit_input = json!({ "paths": ["/work/notes.txt"], "kind": "edit" });
    let read_input = json!({ "file_path": "/work/missing.txt" });
    let write_input = json!({ "paths": ["/work/new.txt"], "kind": "write" });
    let expected = vec![
        message("I'll inspect the file."),
        running("toolu_01", "Bash", bash_input.clone()),
        completed("toolu_01", "Bash", bash_input, "notes.txt\n", Some(false)),
        // A file edit keeps only its paths and change kind, never its content.
        running("toolu_02", "Edit", edit_input.clone()),
        completed(
            "toolu_02",
            "Edit",
            edit_input,
            "The file /work/notes.txt has been updated.",
            Some(false),
        ),
        // A Write keeps only its path, never the body it wrote.
        running("toolu_04", "Write", write_input.clone()),
        completed(
            "toolu_04",
            "Write",
            write_input,
            "File created successfully at: /work/new.txt",
            Some(false),
        ),
        running("toolu_03", "Read", read_input.clone()),
        completed(
            "toolu_03",
            "Read",
            read_input,
            "File does not exist.",
            Some(true),
        ),
        summary("Updated notes.txt."),
    ];
    assert_eq!(activities, expected);

    assert_eq!(facts.model.as_deref(), Some("claude-sonnet-5-5"));
    assert_eq!(
        facts.session_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000001")
    );
    assert_eq!(
        facts.usage,
        usage(Some(1200), Some(90), Some(800), Some(30), None)
    );
}

#[test]
fn claude_subagent_events_are_ignored() {
    let (activities, _) = parse(HarnessKind::Claude, CLAUDE);

    // The fixture contains an assistant text emitted under a non-null
    // `parent_tool_use_id`; it must not appear as a top-level Message.
    assert!(!activities.contains(&message("Nested agent result.")));
}

#[test]
fn codex_stream_normalizes_into_messages_tool_calls_and_summary() {
    let (activities, facts) = parse(HarnessKind::Codex, CODEX);

    let ls_command = json!("/bin/sh -lc 'ls -la /work'");
    let cat_command = json!("/bin/sh -lc 'cat /work/missing.txt'");
    let change_input = json!({ "paths": ["/work/notes.txt"], "kind": "update" });
    let expected = vec![
        message("I'll list the directory."),
        running("item_1", "command_execution", ls_command.clone()),
        completed(
            "item_1",
            "command_execution",
            ls_command,
            "notes.txt\n",
            Some(false),
        ),
        running("item_2", "file_change", change_input.clone()),
        Activity::ToolCall(ToolCall {
            key: "item_2".to_owned(),
            name: "file_change".to_owned(),
            input: change_input,
            output: None,
            is_error: None,
            status: ActivityStatus::Completed,
        }),
        running("item_3", "command_execution", cat_command.clone()),
        completed(
            "item_3",
            "command_execution",
            cat_command,
            "cat: /work/missing.txt: No such file or directory\n",
            Some(true),
        ),
        message("Updated notes.txt."),
        summary("Updated notes.txt."),
    ];
    assert_eq!(activities, expected);

    // Codex never emits a model name.
    assert_eq!(facts.model, None);
    assert_eq!(
        facts.session_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000002")
    );
    // `input_tokens - cached_input_tokens` and no Pi/Claude keys.
    assert_eq!(
        facts.usage,
        usage(Some(400), Some(50), Some(600), Some(20), Some(10))
    );
}

#[test]
fn pi_stream_normalizes_into_messages_tool_calls_and_summary() {
    let (activities, facts) = parse(HarnessKind::Pi, PI);

    let bash_input = json!({ "command": "ls -la /work" });
    let read_input = json!({ "path": "/work/missing.txt" });
    let edit_input = json!({ "paths": ["/work/notes.txt"], "kind": "edit" });
    let write_input = json!({ "paths": ["/work/new.txt"], "kind": "write" });
    let expected = vec![
        running("call_bash", "bash", bash_input.clone()),
        running("call_read", "read", read_input.clone()),
        completed(
            "call_read",
            "read",
            read_input,
            "File not found.",
            Some(true),
        ),
        completed("call_bash", "bash", bash_input, "notes.txt\n", Some(false)),
        running("call_edit", "edit", edit_input.clone()),
        completed(
            "call_edit",
            "edit",
            edit_input,
            "Successfully replaced 1 block(s).",
            Some(false),
        ),
        // A write keeps only its path, never the body it wrote.
        running("call_write", "write", write_input.clone()),
        completed(
            "call_write",
            "write",
            write_input,
            "Wrote /work/new.txt.",
            Some(false),
        ),
        message("Updated notes.txt."),
        summary("Updated notes.txt."),
    ];
    assert_eq!(activities, expected);

    assert_eq!(facts.model.as_deref(), Some("pi-test-model"));
    assert_eq!(
        facts.session_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000003")
    );
    // Summed over both assistant `message_end` usages; Pi reasoning stays unset.
    assert_eq!(
        facts.usage,
        usage(Some(1200), Some(50), Some(100), Some(5), None)
    );
}

#[test]
fn unparsable_lines_are_skipped_for_every_harness() {
    let lines = [
        "",
        "   ",
        "not json",
        "{\"type\":",
        "{\"type\":\"assistant\",\"message\":{\"content\":\"not-an-array\"}}",
        "null",
        "[]",
    ];
    for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
        let mut parser = ActivityParser::new(kind);
        for line in lines {
            assert!(
                parser.push_line(line).is_empty(),
                "{kind:?} emitted activity for {line:?}"
            );
        }
        assert_eq!(parser.facts(), &RunFacts::default());
    }
}

#[test]
fn an_unpaired_tool_start_stays_running() {
    let mut parser = ActivityParser::new(HarnessKind::Claude);
    let start = json!({
        "type": "assistant",
        "message": {
            "role": "assistant",
            "content": [{
                "type": "tool_use",
                "id": "toolu_x",
                "name": "Bash",
                "input": { "command": "true" }
            }]
        },
        "parent_tool_use_id": null
    });

    assert_eq!(
        parser.push_line(&start.to_string()),
        vec![running("toolu_x", "Bash", json!({ "command": "true" }))]
    );
}

#[test]
fn a_tool_result_without_a_start_is_skipped() {
    let mut parser = ActivityParser::new(HarnessKind::Claude);
    let result = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "toolu_missing",
                "content": "orphan",
                "is_error": false
            }]
        },
        "parent_tool_use_id": null
    });

    assert!(parser.push_line(&result.to_string()).is_empty());
}

#[test]
fn facts_accumulate_incrementally() {
    let mut parser = ActivityParser::new(HarnessKind::Pi);
    assert!(parser
        .push_line(r#"{"type":"session","id":"s1"}"#)
        .is_empty());
    assert_eq!(parser.facts().session_id.as_deref(), Some("s1"));
    assert_eq!(parser.facts().model, None);

    let assistant = json!({
        "type": "message_end",
        "message": {
            "role": "assistant",
            "content": [{ "type": "text", "text": "working" }],
            "model": "m1",
            "usage": { "input": 3, "output": 4, "cacheRead": 5, "cacheWrite": 6, "reasoning": 7 }
        }
    });
    assert_eq!(
        parser.push_line(&assistant.to_string()),
        vec![message("working")]
    );
    assert_eq!(parser.facts().model.as_deref(), Some("m1"));
    assert_eq!(
        parser.facts().usage,
        usage(Some(3), Some(4), Some(5), Some(6), None)
    );
}

#[test]
fn claude_notifications_and_error_results_become_items_without_a_summary_verdict() {
    let stream = [
        json!({"type":"system","subtype":"task_notification","summary":"background finished","status":"completed"}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"working"}]},"parent_tool_use_id":null}),
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"x"}}]},"parent_tool_use_id":null}),
        json!({"type":"tool_progress","tool_use_id":"t1","tool_name":"Bash","heartbeat":true,"elapsed_time_seconds":3}),
        json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom","usage":{"input_tokens":3,"output_tokens":1}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (activities, facts) = parse(HarnessKind::Claude, &stream);
    assert_eq!(
        activities,
        vec![
            notification("background finished"),
            message("working"),
            running("t1", "Bash", json!({"command": "x"})),
            error("boom"),
        ],
        "tool_progress remains only in the archive; it does not add or update an Activity row"
    );
    assert_eq!(facts.usage, usage(Some(3), Some(1), None, None, None));
}

#[test]
fn codex_error_items_and_failed_turns_become_errors_and_keep_usage() {
    let stream = [
        json!({"type":"thread.started","thread_id":"th"}),
        json!({"type":"item.completed","item":{"id":"e1","type":"error","message":"bad tool"}}),
        json!({"type":"turn.failed","error":{"message":"turn broke"}}),
        json!({"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":4,"output_tokens":2,"reasoning_output_tokens":1}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (activities, facts) = parse(HarnessKind::Codex, &stream);
    assert_eq!(
        activities,
        vec![error("bad tool"), error("turn broke")],
        "errors are projected and never become a summary or verdict"
    );
    assert_eq!(facts.session_id.as_deref(), Some("th"));
    assert_eq!(facts.usage, usage(Some(6), Some(2), Some(4), None, Some(1)));
}

#[test]
fn pi_streaming_deltas_coalesce_and_tool_progress_stays_out_of_activity() {
    let mut lines = vec![
        json!({"type":"session","id":"s1"}).to_string(),
        json!({"type":"message_start","message":{"role":"assistant","content":[]}}).to_string(),
    ];
    // A burst of deltas must not create one row per chunk.
    for index in 0..200 {
        lines.push(
            json!({
                "type":"message_update",
                "assistantMessageEvent": {"type":"text_delta","delta": format!("{index}")}
            })
            .to_string(),
        );
    }
    lines.extend([
        json!({"type":"message_end","message":{"role":"assistant","model":"m1","stopReason":"stop","content":[{"type":"text","text":"hello"}],"usage":{"input":5,"output":2}}}).to_string(),
        json!({"type":"tool_execution_start","toolCallId":"c1","toolName":"bash","args":{"command":"x"}}).to_string(),
        json!({"type":"tool_execution_update","toolCallId":"c1","toolName":"bash","args":{"command":"x"},"partialResult":{"content":"partial"}}).to_string(),
        json!({"type":"tool_execution_end","toolCallId":"c1","toolName":"bash","result":{"content":"done"},"isError":false}).to_string(),
        json!({"type":"message_end","message":{"role":"assistant","model":"m1","stopReason":"error","rawStopReason":"overloaded","content":[]}}).to_string(),
    ]);
    let (activities, facts) = parse(HarnessKind::Pi, &lines.join("\n"));
    assert_eq!(
        activities,
        vec![
            message("hello"),
            running("c1", "bash", json!({"command": "x"})),
            completed("c1", "bash", json!({"command": "x"}), "done", Some(false)),
            error("overloaded"),
            summary("hello"),
        ],
        "deltas are coalesced into the final message; tool progress remains archive-only"
    );
    assert_eq!(facts.usage, usage(Some(5), Some(2), None, None, None));
}
