//! Claude Code native events: background tasks, reasoning projection and its bounds, tool
//! completion without a start, unknown-type grouping, write line counts, and protocol control
//! that is never Activity.

use execution::ActivityParser;
use protocol as p;
use serde_json::json;

use super::support::{assert_archive_roundtrip, parse, private_tempdir, stream};

#[test]
fn claude_background_tasks_publish_and_errors_map_to_their_kinds() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"task_started","task_id":"bg1","description":"build"}),
        json!({"type":"system","subtype":"task_notification","task_id":"bg1","status":"completed","summary":"built","duration_ms":1200}),
        json!({"type":"system","subtype":"code_change_published","provider":"github","action":"published","identifier":"pr-9","url":"https://example.com/pr/9"}),
        json!({"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom","usage":{"input_tokens":3,"output_tokens":1}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _facts) = parse(execution::HarnessKind::Claude, &stream);

    let task_items: Vec<_> = events
        .iter()
        .filter(|event| matches!(&event.data, p::ActivityData::BackgroundTask(_)))
        .collect();
    assert_eq!(task_items.len(), 2);
    assert_eq!(task_items[0].key, task_items[1].key);
    assert!(matches!(
        &task_items[0].data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Running && data.task_id == "bg1"
    ));
    assert!(matches!(
        &task_items[1].data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.duration_ms == Some(1200)
                && data.reported_status.as_deref() == Some("completed")
    ));

    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Notification(data)
            if data.url.as_deref() == Some("https://example.com/pr/9")
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text == "boom"
    )));
}

#[test]
fn claude_reasoning_keeps_emitted_text_and_the_display_summary_distinct() {
    let stream = [
        json!({"type":"assistant","message":{"content":[{
            "type":"thinking","thinking":"Visible synthetic reasoning","signature":"opaque-signature-token",
            "durationMs":840,"summary":"Plan the change"
        }]},"uuid":"u1"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning = events
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.duration_ms, Some(840));
            assert_eq!(data.text.as_deref(), Some("Visible synthetic reasoning"));
            assert_eq!(data.display_summary.as_deref(), Some("Plan the change"));
            assert_eq!(data.estimated_tokens, None);
        }
        _ => unreachable!(),
    }
    let serialized = serde_json::to_string(&reasoning.data).unwrap();
    assert!(
        serialized.contains("Visible synthetic reasoning"),
        "{serialized}"
    );
    assert!(
        !serialized.contains("opaque-signature-token"),
        "{serialized}"
    );
}

#[test]
fn claude_projects_non_redacted_thinking_text_and_ignores_redacted_blocks() {
    // A synthetic pair of native blocks: one non-redacted thinking body and one encrypted
    // redacted block. The bytes include CRLF and a final line without a newline so the archive
    // check covers byte fidelity, not a normalized rewrite.
    let raw = concat!(
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"thinking\",",
        "\"thinking\":\"Visible synthetic reasoning\",\"signature\":\"opaque-signature-token\"},",
        "{\"type\":\"redacted_thinking\",\"data\":\"encrypted-payload-token\",",
        "\"signature\":\"redacted-signature-token\"}]},\"uuid\":\"u1\"}\r\n",
        "{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"DONE\"}"
    );
    let (events, _) = parse(execution::HarnessKind::Claude, raw);
    let reasoning: Vec<_> = events
        .into_iter()
        .filter(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .collect();
    assert_eq!(reasoning.len(), 1, "the encrypted block is not Activity");
    let reasoning = &reasoning[0];
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.text.as_deref(), Some("Visible synthetic reasoning"));
            assert_eq!(data.display_summary, None);
            assert_eq!(data.duration_ms, None);
            assert_eq!(data.estimated_tokens, None);
        }
        _ => unreachable!(),
    }
    let serialized = serde_json::to_string(&reasoning.data).unwrap();
    assert!(
        !serialized.contains("opaque-signature-token"),
        "{serialized}"
    );
    assert!(
        !serialized.contains("encrypted-payload-token"),
        "{serialized}"
    );
    assert!(
        !serialized.contains("redacted-signature-token"),
        "{serialized}"
    );

    // Raw capture is independent of projection: compression preserves the exact bytes.
    let dir = private_tempdir();
    let path = dir.path().join("events.jsonl");
    protocol::write_private_file_atomic(&path, raw.as_bytes()).unwrap();
    assert_archive_roundtrip(&path, raw);
}

#[test]
fn claude_thinking_text_is_bounded_with_an_explicit_truncation_marker() {
    const LIMIT: usize = 8 * 1024;
    assert_eq!(LIMIT, p::MAX_REASONING_TEXT_BYTES);
    for (label, oversized) in [
        ("ascii", format!("HEAD{}TAIL", "x".repeat(LIMIT + 4096))),
        ("multibyte", format!("HEAD{}TAIL", "汉字🙂".repeat(2_000))),
    ] {
        let stream = json!({"type":"assistant","message":{"content":[{
            "type":"thinking","thinking":oversized
        }]},"uuid":"u1"})
        .to_string();
        let (events, _) = parse(execution::HarnessKind::Claude, &stream);
        let reasoning = events
            .into_iter()
            .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
            .expect("a reasoning item");
        match &reasoning.data {
            p::ActivityData::Reasoning(data) => {
                let text = data.text.as_deref().expect("bounded thinking text");
                assert!(
                    text.len() <= LIMIT,
                    "{label}: the stored field respects the 8 KiB bound"
                );
                assert!(text.starts_with("HEAD"), "{label}: {text:?}");
                assert!(text.ends_with("TAIL"), "{label}: {text:?}");
                assert_eq!(
                    text.matches("\n... [truncated ").count(),
                    1,
                    "{label}: one explicit marker"
                );
            }
            _ => unreachable!(),
        }
    }
}

#[test]
fn claude_summary_only_thinking_never_becomes_emitted_text() {
    let stream = json!({"type":"assistant","message":{"content":[{
        "type":"thinking","summary":"Provider-designated summary"
    }]},"uuid":"u1"})
    .to_string();
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning = events
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.text, None);
            assert_eq!(
                data.display_summary.as_deref(),
                Some("Provider-designated summary")
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn an_unpaired_tool_start_is_emitted_running() {
    let mut parser = ActivityParser::new(execution::HarnessKind::Claude);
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

    let events = parser.push_line(&start.to_string());
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].status, Some(p::ActivityStatus::Running));
    assert!(matches!(
        &events[0].data,
        p::ActivityData::ToolCall(data) if data.input.as_ref().unwrap()["command"] == "true"
    ));
}

#[test]
fn a_completion_without_a_start_stays_visible() {
    let mut parser = ActivityParser::new(execution::HarnessKind::Claude);
    let result = json!({
        "type": "user",
        "message": {
            "role": "user",
            "content": [{
                "type": "tool_result",
                "tool_use_id": "toolu_missing",
                "tool_name": "Read",
                "content": "orphan",
                "is_error": false
            }]
        },
        "parent_tool_use_id": null
    });

    let events = parser.push_line(&result.to_string());
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0].data,
        p::ActivityData::ToolCall(data)
            if data.status == p::ActivityStatus::Completed
                && data.output.as_deref() == Some("orphan")
    ));
}

#[test]
fn claude_known_environment_and_retry_notices_do_not_become_unknown() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"api_retry","attempt":1,"max_retries":9,"error_status":429,"error":"rate_limit"}),
        json!({"type":"system","subtype":"compact_boundary"}),
        json!({"type":"system","subtype":"permission_denied"}),
        json!({"type":"system","subtype":"local_command"}),
        json!({"type":"system","subtype":"informational"}),
        json!({"type":"system","subtype":"turn_duration","duration_ms":12}),
        json!({"type":"rate_limit_event","rate_limit_info":{"status":"allowed"}}),
        json!({"type":"auth_status","isAuthenticating":false}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    assert!(
        events
            .iter()
            .all(|event| !matches!(event.data, p::ActivityData::Unknown(_))),
        "known notices must not become Unknown Activity: {events:?}"
    );
}

#[test]
fn repeated_unknown_native_types_share_one_item_and_grow_their_count() {
    let stream = [
        json!({"type":"mystery","subtype":"a","payload":1}),
        json!({"type":"mystery","subtype":"a","payload":2}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (unknown, _) = parse(execution::HarnessKind::Claude, &stream);
    assert_eq!(unknown.len(), 2, "both observations are emitted");
    assert_eq!(
        unknown[0].key, unknown[1].key,
        "the same native type groups"
    );
    assert!(matches!(
        &unknown[1].data,
        p::ActivityData::Unknown(data) if data.count == 2
    ));
    assert_eq!(unknown[0].source_type.as_deref(), Some("mystery"));
}

#[test]
fn ambiguous_keyless_observations_stay_independent() {
    let stream = [
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"first"}]},"parent_tool_use_id":null}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"second"}]},"parent_tool_use_id":null}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    let messages: Vec<_> = events
        .into_iter()
        .filter(|event| matches!(event.data, p::ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 2, "keyless observations are never merged");
    assert!(messages.iter().all(|event| event.key.is_none()));
}

#[test]
fn claude_control_exchanges_never_become_activity() {
    let stream = [
        json!({"type": "control_request", "request_id": "int-1",
               "request": {"subtype": "interrupt"}}),
        json!({"type": "control_response", "response": {"subtype": "success",
               "request_id": "int-1", "response": {"still_queued": []}}}),
        json!({"type": "system", "subtype": "session_state_changed", "state": "idle"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, facts) = parse(execution::HarnessKind::Claude, &stream);
    super::shared::assert_no_control_activity(&events);
    assert!(events.is_empty(), "no Activity from protocol records");
    assert_eq!(facts, execution::RunFacts::default());
}

#[test]
fn claude_vcs_state_changed_is_ignored_as_metadata() {
    let stream = [
        json!({"type": "system", "subtype": "vcs_state_changed", "state": "clean",
               "branch": "feature"}),
        json!({"type": "system", "subtype": "vcs_state_changed", "state": "dirty"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, facts) = parse(execution::HarnessKind::Claude, &stream);
    assert!(
        events.is_empty(),
        "vcs_state_changed must not produce Activity: {events:?}"
    );
    assert_eq!(facts, execution::RunFacts::default());
}

fn background_events(events: &[execution::ActivityEvent]) -> Vec<&execution::ActivityEvent> {
    events
        .iter()
        .filter(|event| matches!(event.data, p::ActivityData::BackgroundTask(_)))
        .collect()
}

fn background_last<'a>(
    events: &'a [execution::ActivityEvent],
    key: &str,
) -> &'a execution::ActivityEvent {
    events
        .iter()
        .rev()
        .find(|event| {
            event.key.as_deref() == Some(key)
                && matches!(event.data, p::ActivityData::BackgroundTask(_))
        })
        .expect("a background task event")
}

#[test]
fn foreground_bash_task_lifecycle_is_excluded_without_dropping_the_tool_call() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"assistant","uuid":"a1","message":{"content":[
            {"type":"text","text":"Running a foreground command"},
            {"type":"tool_use","id":"toolu_fg","name":"Bash","input":{"command":"echo fg"}}
        ]}}),
        json!({"type":"system","subtype":"task_started","task_id":"toolu_fg",
               "task_type":"local_bash","is_backgrounded":false,"description":"Run foreground bash"}),
        json!({"type":"system","subtype":"task_progress","task_id":"toolu_fg",
               "summary":"still running"}),
        json!({"type":"system","subtype":"task_updated","task_id":"toolu_fg",
               "patch":{"status":"completed"}}),
        json!({"type":"system","subtype":"task_notification","task_id":"toolu_fg",
               "status":"completed","summary":"done","duration_ms":12}),
        json!({"type":"user","uuid":"u1","message":{"content":[
            {"type":"tool_result","tool_use_id":"toolu_fg","content":"fg","is_error":false}
        ]}}),
        json!({"type":"result","subtype":"success","is_error":false}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);

    assert!(
        background_events(&events).is_empty(),
        "explicit foreground task records must not become background Activity"
    );
    assert!(!events
        .iter()
        .any(|event| matches!(event.data, p::ActivityData::Unknown(_))));
    let tools: Vec<_> = events
        .iter()
        .filter(|event| matches!(event.data, p::ActivityData::ToolCall(_)))
        .collect();
    assert_eq!(tools.len(), 2, "the real Bash tool start and result remain");
    assert!(tools
        .iter()
        .all(|event| event.key.as_deref() == Some("tool:toolu_fg")));
    assert_eq!(tools[0].status, Some(p::ActivityStatus::Running));
    assert_eq!(tools[1].status, Some(p::ActivityStatus::Completed));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Message(data)
            if data.text == "Running a foreground command"
    )));
}

#[test]
fn true_background_start_progress_update_and_notification_share_one_item() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"task_started","task_id":"bg1",
               "is_backgrounded":true,"description":"run build"}),
        json!({"type":"system","subtype":"task_progress","task_id":"bg1","summary":"half way"}),
        json!({"type":"system","subtype":"task_updated","task_id":"bg1",
               "patch":{"status":"completed"}}),
        json!({"type":"system","subtype":"task_notification","task_id":"bg1",
               "status":"completed","summary":"built","duration_ms":1200}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    let background = background_events(&events);
    let keys: std::collections::BTreeSet<_> =
        background.iter().map(|event| event.key.clone()).collect();
    assert_eq!(
        keys.len(),
        1,
        "progress and terminal updates never duplicate rows"
    );
    assert_eq!(background[0].key.as_deref(), Some("bg:bg1"));
    assert_eq!(background[0].status, Some(p::ActivityStatus::Running));
    assert!(background.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Running
                && data.summary.as_deref() == Some("half way")
    )));
    let terminal_update = background
        .iter()
        .find(|event| event.source_subtype.as_deref() == Some("task_updated"))
        .expect("terminal update");
    assert!(matches!(
        &terminal_update.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.reported_status.as_deref() == Some("completed")
                && data.description.as_deref() == Some("run build")
    ));
    let last = background.last().expect("notification");
    assert!(matches!(
        &last.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.summary.as_deref() == Some("built")
                && data.duration_ms == Some(1200)
    ));
    assert!(!events
        .iter()
        .any(|event| matches!(event.data, p::ActivityData::Unknown(_))));
}

#[test]
fn terminal_only_update_closes_or_stays_uncertain_without_guessing_success() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"task_updated","task_id":"orphan",
               "patch":{"status":"killed"}}),
        json!({"type":"system","subtype":"task_updated","task_id":"meta",
               "patch":{"description":"metadata only"}}),
        json!({"type":"system","subtype":"task_updated","task_id":"failed",
               "patch":{"status":"failed"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);

    let orphan = background_last(&events, "bg:orphan");
    assert!(matches!(
        &orphan.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.reported_status.as_deref() == Some("killed")
    ));
    let meta = background_last(&events, "bg:meta");
    assert!(matches!(
        &meta.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Running
                && data.reported_status.is_none()
    ));
    let failed = background_last(&events, "bg:failed");
    assert!(matches!(
        &failed.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.reported_status.as_deref() == Some("failed")
    ));
    assert!(!events
        .iter()
        .any(|event| matches!(event.data, p::ActivityData::Unknown(_))));
}

#[test]
fn claude_background_window_evicts_oldest_and_pins_active_tasks() {
    const WINDOW: usize = 256;
    let mut records = vec![
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"task_started","task_id":"active",
               "is_backgrounded":true,"description":"long"}),
    ];
    for index in 0..=WINDOW {
        let id = format!("bg{index}");
        records.push(
            json!({"type":"system","subtype":"task_started","task_id":id,
            "is_backgrounded":true,"description":"short"}),
        );
        records.push(
            json!({"type":"system","subtype":"task_notification","task_id":id,
            "status":"completed","summary":"done"}),
        );
    }
    // bg0 is evicted after 257 completions. Late correlation-only task records must not reopen
    // it, even when they carry terminal state.
    records.push(
        json!({"type":"system","subtype":"task_progress","task_id":"bg0",
        "summary":"late progress"}),
    );
    records.push(
        json!({"type":"system","subtype":"task_updated","task_id":"bg0",
        "patch":{"status":"completed","description":"late terminal"}}),
    );
    records.push(
        json!({"type":"system","subtype":"task_notification","task_id":"bg0",
        "status":"completed","summary":"late notification"}),
    );
    // New starts remain observable, and the active task stays pinned across the full window.
    records.push(
        json!({"type":"system","subtype":"task_started","task_id":"fresh",
        "is_backgrounded":true,"description":"new"}),
    );
    records.push(
        json!({"type":"system","subtype":"task_progress","task_id":"active",
        "summary":"still running"}),
    );
    records.push(
        json!({"type":"system","subtype":"task_notification","task_id":"active",
        "status":"completed","summary":"finished"}),
    );

    let (events, _) = parse(execution::HarnessKind::Claude, &stream(&records));
    let tasks_for = |id: &str| {
        events
            .iter()
            .filter_map(|event| match &event.data {
                p::ActivityData::BackgroundTask(data)
                    if event.key.as_deref() == Some(&format!("bg:{id}")) =>
                {
                    Some(data)
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    let evicted = tasks_for("bg0");
    assert_eq!(evicted.len(), 2, "evicted terminal task was reopened");
    assert_eq!(evicted[0].status, p::ActivityStatus::Running);
    assert_eq!(evicted[1].status, p::ActivityStatus::Completed);
    assert_eq!(evicted[1].summary.as_deref(), Some("done"));
    let fresh = tasks_for("fresh");
    assert_eq!(fresh.len(), 1);
    assert_eq!(fresh[0].status, p::ActivityStatus::Running);

    let active = tasks_for("active");
    assert_eq!(active.len(), 3, "the active task stays pinned");
    assert_eq!(active[1].summary.as_deref(), Some("still running"));
    assert_eq!(active[2].status, p::ActivityStatus::Completed);
    assert_eq!(active[2].summary.as_deref(), Some("finished"));
}

#[test]
fn claude_foreground_active_id_survives_completed_foreground_window() {
    const WINDOW: usize = 256;
    let mut records = vec![
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"task_started","task_id":"fg-active",
               "is_backgrounded":false,"description":"long foreground"}),
    ];
    for index in 0..=WINDOW {
        let id = format!("fg{index}");
        records.push(
            json!({"type":"system","subtype":"task_started","task_id":id,
            "is_backgrounded":false,"description":"short foreground"}),
        );
        records.push(
            json!({"type":"system","subtype":"task_notification","task_id":id,
            "status":"completed","summary":"done"}),
        );
    }
    records.push(
        json!({"type":"system","subtype":"task_notification","task_id":"fg-active",
        "status":"completed","summary":"finished"}),
    );

    let (events, _) = parse(execution::HarnessKind::Claude, &stream(&records));
    assert!(
        background_events(&events).is_empty(),
        "active foreground ids stay excluded past the completed foreground window"
    );
}

#[test]
fn snapshot_reconciles_background_tasks_without_reviving_terminal_rows() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"background_tasks_changed","tasks":[
            {"task_id":"bg1","task_type":"local_bash","description":"one","status":"running"},
            {"task_id":"bg2","task_type":"local_bash","description":"two"}
        ]}),
        json!({"type":"system","subtype":"task_started","task_id":"bg1",
               "is_backgrounded":true,"description":"one"}),
        json!({"type":"system","subtype":"task_notification","task_id":"bg1",
               "status":"completed","summary":"done"}),
        json!({"type":"system","subtype":"background_tasks_changed","tasks":[
            {"task_id":"bg2","task_type":"local_bash","description":"two"}
        ]}),
        json!({"type":"system","subtype":"task_started","task_id":"bg1",
               "is_backgrounded":true,"description":"one"}),
        json!({"type":"system","subtype":"task_progress","task_id":"bg1",
               "summary":"late progress"}),
        json!({"type":"system","subtype":"background_tasks_changed","tasks":[]}),
        json!({"type":"system","subtype":"task_started","task_id":"bg3",
               "is_backgrounded":true,"description":"late unseen edge"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    let background = background_events(&events);
    let keys: std::collections::BTreeSet<_> =
        background.iter().map(|event| event.key.clone()).collect();
    assert_eq!(
        keys.len(),
        2,
        "the snapshot never creates duplicate or revived task rows"
    );
    assert!(!background
        .iter()
        .any(|event| event.key.as_deref() == Some("bg:bg3")));
    assert!(!events
        .iter()
        .any(|event| matches!(event.data, p::ActivityData::Unknown(_))));

    let bg1 = background_last(&events, "bg:bg1");
    assert!(matches!(
        &bg1.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.summary.as_deref() == Some("done")
                && data.reported_status.as_deref() == Some("completed")
    ));
    let bg2 = background_last(&events, "bg:bg2");
    assert!(matches!(
        &bg2.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Incomplete
    ));
    assert!(
        !background.iter().any(|event| matches!(
            &event.data,
            p::ActivityData::BackgroundTask(data)
                if data.task_id == "bg1" && data.summary.as_deref() == Some("late progress")
        )),
        "late progress must not revive or rewrite a terminal row"
    );
}

#[test]
fn snapshot_ignores_unknown_nonterminal_task_updates_but_keeps_terminal_only() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"background_tasks_changed","tasks":[]}),
        json!({"type":"system","subtype":"task_updated","task_id":"meta",
               "patch":{"description":"metadata only after snapshot"}}),
        json!({"type":"system","subtype":"task_updated","task_id":"running",
               "patch":{"status":"running"}}),
        json!({"type":"system","subtype":"task_updated","task_id":"in-progress",
               "patch":{"status":"in_progress"}}),
        json!({"type":"system","subtype":"task_updated","task_id":"killed",
               "patch":{"status":"killed"}}),
        json!({"type":"system","subtype":"task_updated","task_id":"failed",
               "patch":{"status":"failed"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    let background = background_events(&events);
    for ignored in ["bg:meta", "bg:running", "bg:in-progress"] {
        assert!(
            background
                .iter()
                .all(|event| event.key.as_deref() != Some(ignored)),
            "unknown non-terminal task_updated created {ignored}: {background:?}"
        );
    }
    let killed = background_last(&events, "bg:killed");
    assert!(matches!(
        &killed.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.reported_status.as_deref() == Some("killed")
    ));
    let failed = background_last(&events, "bg:failed");
    assert!(matches!(
        &failed.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.reported_status.as_deref() == Some("failed")
    ));
    assert!(!events
        .iter()
        .any(|event| matches!(event.data, p::ActivityData::Unknown(_))));
}

#[test]
fn empty_task_notification_results_do_not_close_the_active_turn() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"result","subtype":"success","is_error":false,
               "origin":{"kind":"task-notification"},"num_turns":0,"result":""}),
        json!({"type":"result","subtype":"success","is_error":false,
               "terminal_reason":"completed","result":"done","session_id":"s"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, facts) = parse(execution::HarnessKind::Claude, &stream);
    let turn_ends = events
        .iter()
        .filter(|event| {
            matches!(
                &event.data,
                p::ActivityData::Lifecycle(data)
                    if data.scope == p::LifecycleScope::Turn
                        && data.phase == p::LifecyclePhase::End
            )
        })
        .count();
    assert_eq!(
        turn_ends, 0,
        "the plain successful Turn End is filtered from Activity"
    );
    assert_eq!(
        facts.end_outcome,
        Some(p::RunEndOutcome::Completed),
        "only the foreground result closes the turn"
    );

    let only_notification = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"result","subtype":"success","is_error":false,
               "origin":{"kind":"task-notification"},"num_turns":0,"result":""}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (_, facts) = parse(execution::HarnessKind::Claude, &only_notification);
    assert_eq!(
        facts.end_outcome, None,
        "an ignored notification result leaves the open turn inconclusive"
    );
}

#[test]
fn legacy_task_events_without_flags_and_missing_ids_stay_honest() {
    let stream = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"task_started","task_id":"legacy",
               "description":"old background task"}),
        json!({"type":"system","subtype":"task_notification","task_id":"legacy",
               "summary":"finished without status"}),
        json!({"type":"system","subtype":"task_started","description":"missing one"}),
        json!({"type":"system","subtype":"task_started","description":"missing two"}),
        json!({"type":"system","subtype":"task_started","is_backgrounded":false,
               "description":"foreground without id"}),
        json!({"type":"system","subtype":"task_notification","summary":"missing notice"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);

    let legacy = background_last(&events, "bg:legacy");
    assert!(matches!(
        &legacy.data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed
                && data.reported_status.is_none()
                && data.summary.as_deref() == Some("finished without status")
    ));
    let missing: Vec<_> = background_events(&events)
        .into_iter()
        .filter(|event| event.key.is_none())
        .collect();
    assert_eq!(
        missing.len(),
        3,
        "missing-ID records remain independent; the explicit foreground record is excluded"
    );
    assert!(missing.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::BackgroundTask(data) if data.description.as_deref() == Some("missing one")
    )));
    assert!(missing.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::BackgroundTask(data) if data.description.as_deref() == Some("missing two")
    )));
    assert!(background_events(&events)
        .iter()
        .all(|event| event.key.as_deref() != Some("bg:unknown")));
    assert!(!events
        .iter()
        .any(|event| matches!(event.data, p::ActivityData::Unknown(_))));
}

#[test]
fn empty_and_blank_thinking_blocks_emit_no_reasoning_row() {
    let stream = [
        json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":""}]},"uuid":"u1"}),
        json!({"type":"assistant","message":{"content":[{"type":"thinking","summary":"   "}]},"uuid":"u2"}),
        json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"  ","summary":null}]},"uuid":"u3"}),
        json!({"type":"assistant","message":{"content":[{"type":"thinking","thinking":"real","summary":"  "}]},"uuid":"u4"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Reasoning(data) => Some(data),
            _ => None,
        })
        .collect();
    assert_eq!(
        reasoning.len(),
        1,
        "only the nonblank thinking block is kept"
    );
    assert_eq!(reasoning[0].text.as_deref(), Some("real"));
    assert_eq!(
        reasoning[0].display_summary, None,
        "a whitespace-only summary is filtered"
    );
}
