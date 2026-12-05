//! Harness stdout parsers: Claude Code, Codex, and Pi JSONL normalize into the shared typed
//! Activity events plus run facts, and malformed input is skipped rather than fatal.

use myrlet_protocol as p;
use myrlet_worker::{ActivityEvent, ActivityParser, Projected, RunFacts, Usage};
use serde_json::json;

const CLAUDE: &str = include_str!("fixtures/activity/claude.jsonl");
const CODEX: &str = include_str!("fixtures/activity/codex.jsonl");
const PI: &str = include_str!("fixtures/activity/pi.jsonl");

fn parse(kind: myrlet_worker::HarnessKind, jsonl: &str) -> (Vec<Projected>, RunFacts) {
    let mut parser = ActivityParser::new(kind);
    let mut projected = Vec::new();
    for line in jsonl.lines() {
        projected.extend(parser.push_line(line));
    }
    projected.extend(parser.finish());
    (projected, parser.facts().clone())
}

fn events(projected: Vec<Projected>) -> Vec<ActivityEvent> {
    projected
        .into_iter()
        .filter_map(|entry| match entry {
            Projected::Item(event) => Some(event),
            Projected::Summary(_) => None,
        })
        .collect()
}

fn summaries(projected: &[Projected]) -> Vec<String> {
    projected
        .iter()
        .filter_map(|entry| match entry {
            Projected::Summary(text) => Some(text.clone()),
            Projected::Item(_) => None,
        })
        .collect()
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
fn claude_stream_projects_the_typed_kinds_with_evidence_based_file_counts() {
    let (projected, facts) = parse(myrlet_worker::HarnessKind::Claude, CLAUDE);
    let events = events(projected.clone());

    // Session boundary from `system/init`, and the closing boundary from `result`.
    assert!(matches!(
        events[0].data,
        p::ActivityData::Lifecycle(ref data)
            if data.scope == p::LifecycleScope::Session && data.phase == p::LifecyclePhase::Start
    ));
    assert!(events.iter().any(|event| matches!(
        event.data,
        p::ActivityData::Lifecycle(ref data) if data.phase == p::LifecyclePhase::End
    )));

    // Assistant text.
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Message(data)
            if data.role == p::MessageRole::Assistant && data.text == "I'll inspect the file."
    )));

    // Shell command: running, progress heartbeat, then completion on the same key.
    let command_runs: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::Command(data) if data.command == "ls -la /work")
        })
        .collect();
    assert_eq!(command_runs.len(), 3);
    assert_eq!(command_runs[0].status, Some(p::ActivityStatus::Running));
    assert_eq!(command_runs[1].status, Some(p::ActivityStatus::Running));
    assert!(matches!(
        &command_runs[1].data,
        p::ActivityData::Command(data) if data.progress.as_deref() == Some("elapsed 2s")
    ));
    assert_eq!(command_runs[2].status, Some(p::ActivityStatus::Completed));
    assert!(command_runs
        .iter()
        .all(|event| event.key == command_runs[0].key));
    assert!(matches!(
        &command_runs[2].data,
        p::ActivityData::Command(data) if data.output.as_deref() == Some("notes.txt\n")
    ));

    // An Edit keeps only paths and evidence-based counts (old/new are one line each).
    let edit = events
        .iter()
        .find(|event| {
            matches!(&event.data, p::ActivityData::FileChange(data)
                if data.status == p::ActivityStatus::Completed
                    && data.files.first().is_some_and(|file| file.path == "/work/notes.txt"))
        })
        .expect("completed edit");
    match &edit.data {
        p::ActivityData::FileChange(data) => {
            assert_eq!(data.files[0].action, p::FileAction::Modify);
            assert_eq!(data.files[0].added_lines, Some(1));
            assert_eq!(data.files[0].deleted_lines, Some(1));
        }
        _ => unreachable!(),
    }

    // A Write keeps only its path and content-derived count, never the body.
    let write = events
        .iter()
        .find(|event| {
            matches!(&event.data, p::ActivityData::FileChange(data)
                if data.status == p::ActivityStatus::Completed
                    && data.files.first().is_some_and(|file| file.path == "/work/new.txt"))
        })
        .expect("completed write");
    match &write.data {
        p::ActivityData::FileChange(data) => {
            assert_eq!(data.files[0].action, p::FileAction::Create);
            assert_eq!(data.files[0].added_lines, Some(1));
            assert_eq!(data.files[0].deleted_lines, Some(0));
        }
        _ => unreachable!(),
    }

    // A dedicated Read becomes `fileRead`, with its range fields.
    let read = events
        .iter()
        .find(|event| {
            matches!(&event.data, p::ActivityData::FileRead(data)
                if data.status == p::ActivityStatus::Completed)
        })
        .expect("file read");
    match &read.data {
        p::ActivityData::FileRead(data) => {
            assert_eq!(data.path.as_deref(), Some("/work/missing.txt"));
            assert_eq!(data.is_error, Some(true));
        }
        _ => unreachable!(),
    }

    // A nested assistant event is projected with parent-tool attribution.
    let nested = events
        .iter()
        .find(|event| {
            matches!(&event.data, p::ActivityData::Message(data)
                if data.text == "Nested agent result.")
        })
        .expect("nested message is projected, not silently dropped");
    assert_eq!(nested.parent_key.as_deref(), Some("tool:toolu_agent"));

    // Background start/completion pair by task ID, a publication notice, and an unknown event.
    let background: Vec<_> = events
        .iter()
        .filter(|event| matches!(&event.data, p::ActivityData::BackgroundTask(_)))
        .collect();
    assert_eq!(background.len(), 2);
    assert_eq!(background[0].key, background[1].key);
    assert!(matches!(
        &background[1].data,
        p::ActivityData::BackgroundTask(data)
            if data.status == p::ActivityStatus::Completed && data.duration_ms == Some(1500)
    ));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Notification(data)
            if data.url.as_deref() == Some("https://example.com/pr/42")
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(_) if event.source_type.as_deref() == Some("mystery_event")
    )));

    assert_eq!(summaries(&projected), vec!["Updated notes.txt."]);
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
fn codex_stream_projects_turns_items_and_command_exit() {
    let (projected, facts) = parse(myrlet_worker::HarnessKind::Codex, CODEX);
    let events = events(projected.clone());

    assert!(events.iter().any(|event| matches!(
        event.data,
        p::ActivityData::Lifecycle(ref data)
            if data.scope == p::LifecycleScope::Turn && data.phase == p::LifecyclePhase::End
    )));

    let ls = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::Command(data) if data.command.contains("ls -la /work"))
        })
        .collect::<Vec<_>>();
    assert_eq!(ls.len(), 2);
    assert!(matches!(
        &ls[1].data,
        p::ActivityData::Command(data)
            if data.exit_code == Some(0) && data.is_error == Some(false)
    ));

    let cat = events
        .iter()
        .find(|event| {
            matches!(&event.data, p::ActivityData::Command(data)
                if data.command.contains("cat /work/missing.txt")
                    && data.status == p::ActivityStatus::Completed)
        })
        .expect("failed command");
    assert!(matches!(
        &cat.data,
        p::ActivityData::Command(data)
            if data.exit_code == Some(1) && data.is_error == Some(true)
    ));

    // A `file_change` keeps per-path actions; no line counts are invented.
    let change = events
        .iter()
        .find(|event| matches!(&event.data, p::ActivityData::FileChange(_)))
        .expect("file change");
    match &change.data {
        p::ActivityData::FileChange(data) => {
            assert_eq!(data.files[0].path, "/work/notes.txt");
            assert_eq!(data.files[0].action, p::FileAction::Modify);
            assert_eq!(data.files[0].added_lines, None);
            assert_eq!(data.files[0].deleted_lines, None);
        }
        _ => unreachable!(),
    }

    // Reasoning is projected without its verbatim text or a fabricated duration.
    let reasoning = events
        .iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("reasoning item");
    assert!(matches!(
        &reasoning.data,
        p::ActivityData::Reasoning(data)
            if data.duration_ms.is_none() && data.display_summary.is_none()
    ));
    assert!(!serde_json::to_string(&reasoning.data)
        .unwrap()
        .contains("RAW-REASONING"));

    // A multi-file change keeps per-path actions and leaves counts unknown.
    let multi = events
        .iter()
        .find_map(|event| match &event.data {
            p::ActivityData::FileChange(data) if data.files.len() == 2 => Some(data),
            _ => None,
        })
        .expect("multi-file change");
    assert_eq!(multi.files[0].path, "/work/a.txt");
    assert_eq!(multi.files[0].action, p::FileAction::Modify);
    assert_eq!(multi.files[1].path, "/work/b.txt");
    assert_eq!(multi.files[1].action, p::FileAction::Create);
    assert!(multi
        .files
        .iter()
        .all(|file| file.added_lines.is_none() && file.deleted_lines.is_none()));

    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(_) if event.source_type.as_deref() == Some("mystery_item")
    )));

    assert_eq!(summaries(&projected), vec!["Updated notes.txt."]);
    assert_eq!(facts.model, None);
    assert_eq!(
        facts.session_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000002")
    );
    assert_eq!(
        facts.usage,
        usage(Some(400), Some(50), Some(600), Some(20), Some(10))
    );
}

#[test]
fn pi_stream_reconciles_tool_representations_and_counts_completed_edits() {
    let (projected, facts) = parse(myrlet_worker::HarnessKind::Pi, PI);
    let events = events(projected.clone());

    // Session, agent and turn boundaries.
    for scope in [
        p::LifecycleScope::Session,
        p::LifecycleScope::Agent,
        p::LifecycleScope::Turn,
    ] {
        assert!(events.iter().any(|event| matches!(
            event.data,
            p::ActivityData::Lifecycle(ref data) if data.scope == scope
        )));
    }

    // The assistant message's tool block and the standalone execution event share one key.
    let bash = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::Command(data) if data.command.contains("ls -la /work"))
        })
        .collect::<Vec<_>>();
    assert!(!bash.is_empty());
    assert!(bash
        .iter()
        .all(|event| event.key.as_deref() == Some("pi-tool:call_bash")));
    assert!(bash.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Command(data)
            if data.status == p::ActivityStatus::Completed
                && data.output.as_deref() == Some("notes.txt\n")
                && data.duration_ms == Some(120)
    )));

    // Thinking is projected as metadata only, with its display summary.
    let reasoning = events
        .iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("reasoning item");
    assert!(matches!(
        &reasoning.data,
        p::ActivityData::Reasoning(data)
            if data.status == p::ActivityStatus::Completed
                && data.display_summary.as_deref() == Some("Consider the notes file")
    ));
    assert!(!serde_json::to_string(&reasoning.data)
        .unwrap()
        .contains("RAW-PI-THINKING"));

    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(_) if event.source_type.as_deref() == Some("mystery_pi")
    )));

    let read = events
        .iter()
        .find(|event| matches!(&event.data, p::ActivityData::FileRead(_)))
        .expect("file read");
    assert!(matches!(
        &read.data,
        p::ActivityData::FileRead(data) if data.path.as_deref() == Some("/work/missing.txt")
    ));

    let edit = events
        .iter()
        .find(|event| {
            matches!(&event.data, p::ActivityData::FileChange(data)
                if data.status == p::ActivityStatus::Completed
                    && data.files.first().is_some_and(|file| file.path == "/work/notes.txt"))
        })
        .expect("completed edit");
    match &edit.data {
        p::ActivityData::FileChange(data) => {
            assert_eq!(data.files[0].added_lines, Some(1));
            assert_eq!(data.files[0].deleted_lines, Some(1));
        }
        _ => unreachable!(),
    }

    let write = events
        .iter()
        .find(|event| {
            matches!(&event.data, p::ActivityData::FileChange(data)
                if data.status == p::ActivityStatus::Completed
                    && data.files.first().is_some_and(|file| file.path == "/work/new.txt"))
        })
        .expect("completed write");
    match &write.data {
        p::ActivityData::FileChange(data) => {
            assert_eq!(data.files[0].action, p::FileAction::Create);
            assert_eq!(data.files[0].added_lines, Some(1));
            assert_eq!(data.files[0].deleted_lines, Some(0));
        }
        _ => unreachable!(),
    }

    assert_eq!(summaries(&projected), vec!["Updated notes.txt."]);
    assert_eq!(facts.model.as_deref(), Some("pi-test-model"));
    assert_eq!(
        facts.session_id.as_deref(),
        Some("00000000-0000-4000-8000-000000000003")
    );
    assert_eq!(
        facts.usage,
        usage(Some(1200), Some(50), Some(100), Some(5), None)
    );
}

#[test]
fn pi_message_roles_follow_the_native_role_and_summary_stays_assistant_only() {
    // Synthetic Pi-shaped JSONL: a user message streamed as a content snapshot plus a delta,
    // an assistant message streamed the same way, system and user snapshots delivered only by
    // `message_end`, and an end-only assistant message that supplies the Summary.
    let stream = [
        json!({"type":"session","version":3,"id":"s-role","cwd":"/work"}),
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_start","message":{"role":"user"}}),
        json!({"type":"message_update","message":{"role":"user","content":[{"type":"text","text":"Please "}]}}),
        json!({"type":"message_update","message":{"role":"user"},"delta":{"type":"text_delta","text":"update notes.txt."},"contentIndex":0}),
        json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"Please update notes.txt."}]}}),
        json!({"type":"message_start","message":{"role":"assistant"}}),
        json!({"type":"message_update","message":{"role":"assistant","content":[{"type":"text","text":"Drafting "}]}}),
        json!({"type":"message_update","message":{"role":"assistant"},"delta":{"type":"text_delta","text":"the change."},"contentIndex":0}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"Drafting the change."}],"model":"pi-synthetic-model","usage":{"input":10,"output":4,"cacheRead":0,"cacheWrite":0}}}),
        json!({"type":"message_end","message":{"role":"system","content":[{"type":"text","text":"Context loaded."}]}}),
        json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"Follow-up question."}]}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"All done."}],"model":"pi-synthetic-model"}}),
        json!({"type":"message_end","message":{"role":"user","content":[{"type":"text","text":"Thanks."}]}}),
        json!({"type":"turn_end"}),
        json!({"type":"agent_end","messages":[]}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(myrlet_worker::HarnessKind::Pi, &stream);
    let events = events(projected.clone());

    let roles = |text: &str| {
        events
            .iter()
            .filter_map(|event| match &event.data {
                p::ActivityData::Message(data) if data.text == text => Some(data.role),
                _ => None,
            })
            .collect::<Vec<_>>()
    };

    // Snapshot and streamed delta observations both retain the native role.
    assert_eq!(
        roles("Please "),
        vec![p::MessageRole::User],
        "a streamed user snapshot"
    );
    assert_eq!(
        roles("Please update notes.txt."),
        vec![p::MessageRole::User, p::MessageRole::User],
        "a streamed user delta and its final snapshot"
    );
    assert_eq!(
        roles("Drafting "),
        vec![p::MessageRole::Assistant],
        "a streamed assistant snapshot"
    );
    assert_eq!(
        roles("Drafting the change."),
        vec![p::MessageRole::Assistant, p::MessageRole::Assistant],
        "a streamed assistant delta and its final snapshot"
    );

    // End-only messages and the system role keep their native role too.
    assert_eq!(roles("Context loaded."), vec![p::MessageRole::System]);
    assert_eq!(roles("Follow-up question."), vec![p::MessageRole::User]);
    assert_eq!(roles("All done."), vec![p::MessageRole::Assistant]);
    assert_eq!(roles("Thanks."), vec![p::MessageRole::User]);

    // Only assistant text is eligible as the Deliverable Summary.
    assert_eq!(summaries(&projected), vec!["All done."]);
}

#[test]
fn unparsable_lines_are_skipped_for_every_harness() {
    let lines = ["", "   ", "not json", "{\"type\":", "null", "[]"];
    for kind in [
        myrlet_worker::HarnessKind::Claude,
        myrlet_worker::HarnessKind::Codex,
        myrlet_worker::HarnessKind::Pi,
    ] {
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
fn an_unpaired_tool_start_is_emitted_running() {
    let mut parser = ActivityParser::new(myrlet_worker::HarnessKind::Claude);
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

    let events = events(parser.push_line(&start.to_string()));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].status, Some(p::ActivityStatus::Running));
    assert!(matches!(
        &events[0].data,
        p::ActivityData::Command(data) if data.command == "true"
    ));
}

#[test]
fn a_completion_without_a_start_stays_visible() {
    let mut parser = ActivityParser::new(myrlet_worker::HarnessKind::Claude);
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

    let events = events(parser.push_line(&result.to_string()));
    assert_eq!(events.len(), 1);
    assert!(matches!(
        &events[0].data,
        p::ActivityData::ToolCall(data)
            if data.status == p::ActivityStatus::Completed
                && data.output.as_deref() == Some("orphan")
    ));
}

#[test]
fn facts_accumulate_incrementally() {
    let mut parser = ActivityParser::new(myrlet_worker::HarnessKind::Pi);
    assert!(parser
        .push_line(r#"{"type":"session","id":"s1"}"#)
        .into_iter()
        .all(|entry| matches!(entry, Projected::Item(_))));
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
    let events = events(parser.push_line(&assistant.to_string()));
    assert!(matches!(
        &events[0].data,
        p::ActivityData::Message(data) if data.text == "working"
    ));
    assert_eq!(parser.facts().model.as_deref(), Some("m1"));
    assert_eq!(
        parser.facts().usage,
        usage(Some(3), Some(4), Some(5), Some(6), None)
    );
}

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
    let (projected, facts) = parse(myrlet_worker::HarnessKind::Claude, &stream);
    let events = events(projected);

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
    assert_eq!(facts.usage, usage(Some(3), Some(1), None, None, None));
}

#[test]
fn codex_errors_and_unknown_item_types_are_projected_without_becoming_a_summary() {
    let stream = [
        json!({"type":"thread.started","thread_id":"th"}),
        json!({"type":"item.completed","item":{"id":"e1","type":"error","message":"bad tool"}}),
        json!({"type":"item.completed","item":{"id":"u1","type":"mystery","payload":1}}),
        json!({"type":"turn.failed","error":{"message":"turn broke"}}),
        json!({"type":"turn.completed","usage":{"input_tokens":10,"cached_input_tokens":4,"output_tokens":2,"reasoning_output_tokens":1}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, facts) = parse(myrlet_worker::HarnessKind::Codex, &stream);
    let events = events(projected);

    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text == "bad tool"
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Error(data) if data.text == "turn broke"
    )));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(data) if data.count == 1
            && event.source_type.as_deref() == Some("mystery")
    )));
    assert_eq!(facts.session_id.as_deref(), Some("th"));
    assert_eq!(facts.usage, usage(Some(6), Some(2), Some(4), None, Some(1)));
}

#[test]
fn claude_reasoning_exposes_metadata_only_and_keeps_verbatim_text_in_the_archive() {
    let stream = [
        json!({"type":"assistant","message":{"content":[{
            "type":"thinking","thinking":"secret raw reasoning","signature":"sig",
            "durationMs":840,"summary":"Plan the change"
        }]},"uuid":"u1"}),
        json!({"type":"system","subtype":"thinking_tokens","estimated_tokens":4}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(myrlet_worker::HarnessKind::Claude, &stream);
    let reasoning = events(projected)
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.duration_ms, Some(840));
            assert_eq!(data.display_summary.as_deref(), Some("Plan the change"));
            // A run-scoped estimate without block attribution stays off the item.
            assert_eq!(data.estimated_tokens, None);
        }
        _ => unreachable!(),
    }
    let serialized = serde_json::to_string(&reasoning.data).unwrap();
    assert!(!serialized.contains("secret raw reasoning"), "{serialized}");
    assert!(!serialized.contains("sig"), "{serialized}");
}

#[test]
fn codex_reasoning_has_unknown_duration_and_never_projects_lying_text() {
    let stream = [
        json!({"type":"item.completed","item":{"id":"r1","type":"reasoning","text":"secret reasoning"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(myrlet_worker::HarnessKind::Codex, &stream);
    let reasoning = events(projected)
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.duration_ms, None);
            assert_eq!(data.display_summary, None);
        }
        _ => unreachable!(),
    }
    assert!(!serde_json::to_string(&reasoning.data)
        .unwrap()
        .contains("secret reasoning"));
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
    let (projected, _) = parse(myrlet_worker::HarnessKind::Claude, &stream);
    let unknown = events(projected);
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
fn a_write_counts_a_final_unterminated_line_and_an_empty_file_as_zero() {
    let stream = [
        json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"w1","name":"Write","input":{"file_path":"a","content":"one\ntwo"}}
        ]},"parent_tool_use_id":null}),
        json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"w1","content":"ok","is_error":false}
        ]},"parent_tool_use_id":null}),
        json!({"type":"assistant","message":{"content":[
            {"type":"tool_use","id":"w2","name":"Write","input":{"file_path":"b","content":""}}
        ]},"parent_tool_use_id":null}),
        json!({"type":"user","message":{"content":[
            {"type":"tool_result","tool_use_id":"w2","content":"ok","is_error":false}
        ]},"parent_tool_use_id":null}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(myrlet_worker::HarnessKind::Claude, &stream);
    let events = events(projected);
    let completed: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::FileChange(data) if data.status == p::ActivityStatus::Completed => {
                Some(data)
            }
            _ => None,
        })
        .collect();
    assert_eq!(completed.len(), 2);
    assert_eq!(completed[0].files[0].added_lines, Some(2));
    assert_eq!(completed[0].files[0].deleted_lines, Some(0));
    assert_eq!(completed[1].files[0].added_lines, Some(0));
    assert_eq!(completed[1].files[0].deleted_lines, Some(0));
}

#[test]
fn replaying_a_retained_fixture_never_mutates_its_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("claude.jsonl");
    std::fs::write(&path, CLAUDE).unwrap();
    let before = std::fs::read(&path).unwrap();
    let body = String::from_utf8(before.clone()).unwrap();
    let _ = parse(myrlet_worker::HarnessKind::Claude, &body);
    let after = std::fs::read(&path).unwrap();
    assert_eq!(before, after, "read-only replay preserves the raw bytes");
}

#[test]
fn pi_completion_only_observation_is_still_visible_with_its_specialized_kind() {
    let stream = [
        json!({"type":"tool_execution_end","toolCallId":"b1","toolName":"bash",
               "args":{"command":"echo hi"},
               "result":{"content":[{"type":"text","text":"hi"}]},
               "isError":false,"durationMs":15}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(myrlet_worker::HarnessKind::Pi, &stream);
    let events = events(projected);
    let command = events
        .iter()
        .find(|event| matches!(event.data, p::ActivityData::Command(_)))
        .expect("a completion-only bash call is visible");
    assert!(matches!(
        &command.data,
        p::ActivityData::Command(data)
            if data.status == p::ActivityStatus::Completed
                && data.command == "echo hi"
                && data.output.as_deref() == Some("hi")
                && data.duration_ms == Some(15)
    ));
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
    let (projected, _) = parse(myrlet_worker::HarnessKind::Claude, &stream);
    let messages: Vec<_> = events(projected)
        .into_iter()
        .filter(|event| matches!(event.data, p::ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 2, "keyless observations are never merged");
    assert!(messages.iter().all(|event| event.key.is_none()));
}
