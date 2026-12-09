//! Harness stdout parsers: Claude Code, Codex, and Pi JSONL normalize into the shared typed
//! Activity events plus run facts, and malformed input is skipped rather than fatal.

use std::io::Read;

use execution::{ActivityEvent, ActivityParser, Projected, RunFacts, Usage};
use protocol as p;
use serde_json::json;

// Fixtures are real captures sanitized for the repository:
//   claude.jsonl  claude 2.1.337  `claude -p --input-format stream-json --output-format
//                                 stream-json --verbose --replay-user-messages` (two turns,
//                                 plus a control_request/control_response interrupt exchange)
//   codex.jsonl   codex-cli 0.172.0  `codex app-server` JSON-RPC (initialize, thread/start,
//                                    two turn/start turns, a real fileChange item)
//   pi.jsonl      pi 1.6.0  `pi --mode rpc` (two prompt turns, a get_state reply)
const CLAUDE: &str = include_str!("fixtures/activity/claude.jsonl");
const CODEX: &str = include_str!("fixtures/activity/codex.jsonl");
const PI: &str = include_str!("fixtures/activity/pi.jsonl");

fn parse(kind: execution::HarnessKind, jsonl: &str) -> (Vec<Projected>, RunFacts) {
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
    let (projected, facts) = parse(execution::HarnessKind::Claude, CLAUDE);
    let events = events(projected.clone());

    // One Session boundary from the first `system/init`, even though the process re-emits init
    // every turn; each turn opens and closes its own Turn boundary.
    assert!(matches!(
        events[0].data,
        p::ActivityData::Lifecycle(ref data)
            if data.scope == p::LifecycleScope::Session && data.phase == p::LifecyclePhase::Start
    ));
    let starts = |scope| {
        events
            .iter()
            .filter(|event| {
                matches!(event.data, p::ActivityData::Lifecycle(ref data)
                    if data.scope == scope && data.phase == p::LifecyclePhase::Start)
            })
            .count()
    };
    let ends = |scope| {
        events
            .iter()
            .filter(|event| {
                matches!(event.data, p::ActivityData::Lifecycle(ref data)
                    if data.scope == scope && data.phase == p::LifecyclePhase::End)
            })
            .count()
    };
    assert_eq!(
        starts(p::LifecycleScope::Session),
        1,
        "a repeated init does not reopen the session"
    );
    assert_eq!(
        ends(p::LifecycleScope::Session),
        0,
        "a result never ends the session"
    );
    assert_eq!(
        starts(p::LifecycleScope::Turn),
        2,
        "one Turn Start per re-emitted init"
    );
    assert_eq!(ends(p::LifecycleScope::Turn), 2, "one Turn End per result");

    // Assistant text, one per turn.
    let assistant_text: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::Assistant => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(assistant_text, vec!["DONE", "BYE"]);

    // Shell commands: running, then completion on the same key, for both turns.
    let command_runs: Vec<_> = events
        .iter()
        .filter(|event| matches!(&event.data, p::ActivityData::Command(_)))
        .collect();
    assert_eq!(command_runs.len(), 4, "start and completion per turn");
    assert_eq!(command_runs[0].status, Some(p::ActivityStatus::Running));
    assert_eq!(command_runs[1].status, Some(p::ActivityStatus::Completed));
    assert!(matches!(
        &command_runs[0].data,
        p::ActivityData::Command(data) if data.command == "rtk echo hi"
    ));
    assert!(matches!(
        &command_runs[1].data,
        p::ActivityData::Command(data) if data.output.as_deref() == Some("hi")
    ));
    assert_eq!(command_runs[0].key, command_runs[1].key);
    assert_eq!(command_runs[2].key, command_runs[3].key);

    // Thinking is metadata only: the raw reasoning never appears.
    let reasoning = events
        .iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    assert!(matches!(
        &reasoning.data,
        p::ActivityData::Reasoning(data) if data.display_summary.as_deref() == Some("Reason about the request")
    ));

    // Control exchanges and connection-state notices never become Activity or `unknown`.
    assert!(!events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(_) if event.source_type.as_deref() == Some("control_response")
            || event.source_type.as_deref() == Some("system") && event.source_subtype.as_deref() == Some("session_state_changed")
    )));

    // Replayed user inputs: the first is the startup prompt (excluded), the second is genuine.
    let user_text: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::User => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert!(
        !user_text.iter().any(|text| text.contains("echo hi")),
        "the echoed startup prompt is not Activity: {user_text:?}"
    );
    assert!(
        user_text
            .iter()
            .any(|text| text.contains("echo bye") || text.contains("[Request interrupted by user]")),
        "later genuine input is projected: {user_text:?}"
    );

    // The latest successful result supplies the Summary; the earlier one is superseded.
    assert_eq!(
        summaries(&projected).last().map(String::as_str),
        Some("BYE")
    );
    assert!(events
        .iter()
        .any(|event| matches!(&event.data, p::ActivityData::Error(_))));

    assert_eq!(facts.model.as_deref(), Some("group/deepseek"));
    assert_eq!(
        facts.session_id.as_deref(),
        Some("8f92c685-eeb7-4c0a-9cd8-6c8a9d74a09d")
    );
    // Two `result.usage` deltas are summed; the interrupted turn's zero usage adds nothing.
    // Turn 1: 18201/133 + 19584 read. Turn 2: 207/101 + 37760 read.
    assert_eq!(
        facts.usage,
        usage(Some(18408), Some(234), Some(57344), Some(0), None)
    );
    assert_eq!(
        facts.session_id.as_deref(),
        Some("8f92c685-eeb7-4c0a-9cd8-6c8a9d74a09d"),
        "the first init fixes the run session; later records do not move it"
    );
}

#[test]
fn codex_stream_projects_turns_items_and_command_exit() {
    let (projected, facts) = parse(execution::HarnessKind::Codex, CODEX);
    let events = events(projected.clone());

    // Two turns: started and completed each.
    assert_eq!(
        events
            .iter()
            .filter(|event| matches!(
                event.data,
                p::ActivityData::Lifecycle(ref data)
                    if data.scope == p::LifecycleScope::Turn && data.phase == p::LifecyclePhase::End
            ))
            .count(),
        2
    );

    let ls = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::Command(data) if data.command.contains("echo hi"))
        })
        .collect::<Vec<_>>();
    assert_eq!(ls.len(), 2);
    assert!(matches!(
        &ls[1].data,
        p::ActivityData::Command(data)
            if data.exit_code == Some(0) && data.is_error == Some(false)
                && data.output.as_deref() == Some("hi\n")
    ));
    assert_eq!(ls[0].key, ls[1].key);

    // The second turn's command.
    assert!(events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Command(data) if data.command.contains("echo bye")
    )));

    // A `fileChange` keeps its path, nested kind, and hunk-body line counts.
    let change = events
        .iter()
        .find(|event| {
            matches!(&event.data, p::ActivityData::FileChange(data)
                if data.status == p::ActivityStatus::Completed)
        })
        .expect("completed file change");
    match &change.data {
        p::ActivityData::FileChange(data) => {
            assert_eq!(data.files[0].path, "/work/notes.txt");
            assert_eq!(data.files[0].action, p::FileAction::Modify);
            assert_eq!(data.files[0].added_lines, Some(1));
            assert_eq!(data.files[0].deleted_lines, Some(1));
        }
        _ => unreachable!(),
    }

    // The echoed startup prompt is excluded; the second user turn is projected once.
    let user_text: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::User => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        user_text,
        vec!["Now run `echo bye` with bash and reply BYE."],
        "startup prompt excluded, later user input kept"
    );

    // The latest completed agent message is the Summary.
    assert_eq!(summaries(&projected), vec!["BYE"]);
    assert_eq!(facts.model.as_deref(), Some("group/deepseek"));
    assert_eq!(
        facts.session_id.as_deref(),
        Some("01a24fca-dc77-78f1-b9c6-6591bcce9dea")
    );
    // Sum of every `tokenUsage.last` (four model calls across two turns), never the
    // successive `total`s: non-cached input is (14856-6144) + (24877-6144) + (24897-24832)
    // + (25001-24832).
    assert_eq!(
        facts.usage,
        usage(Some(27679), Some(116), Some(61952), Some(0), Some(0))
    );
}

#[test]
fn pi_stream_reconciles_tool_representations_and_counts_completed_edits() {
    let (projected, facts) = parse(execution::HarnessKind::Pi, PI);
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

    // Bash runs in both turns; the assistant tool block, `tool_execution_*` and the
    // `toolResult` message all collapse onto one row per call.
    for command in ["echo hi", "echo bye"] {
        let runs: Vec<_> = events
            .iter()
            .filter(|event| {
                matches!(&event.data, p::ActivityData::Command(data) if data.command == command)
            })
            .collect();
        assert!(!runs.is_empty(), "{command}");
        let key = runs[0].key.clone();
        assert!(runs.iter().all(|event| event.key == key), "{command}");
        assert!(runs.iter().any(|event| matches!(
            &event.data,
            p::ActivityData::Command(data)
                if data.status == p::ActivityStatus::Completed
                    && data.is_error == Some(false)
                    && data.duration_ms.is_some()
        )));
    }

    // The native text delta stream coalesces into one completed assistant message per turn.
    let completed_assistant: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data)
                if data.role == p::MessageRole::Assistant
                    && data.status == p::ActivityStatus::Completed =>
            {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert!(
        completed_assistant.contains(&"DONE"),
        "{completed_assistant:?}"
    );
    assert!(
        completed_assistant.contains(&"BYE"),
        "{completed_assistant:?}"
    );

    // The echoed startup prompt is excluded; later user input is projected once.
    let user_text: Vec<&str> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) if data.role == p::MessageRole::User => {
                Some(data.text.as_str())
            }
            _ => None,
        })
        .collect();
    assert_eq!(
        user_text,
        vec!["Now run `echo bye` with bash and reply BYE."],
        "startup prompt excluded, later input kept"
    );

    // A `toolResult` message is a tool completion, never a user message or an unknown.
    assert!(!events.iter().any(|event| matches!(
        &event.data,
        p::ActivityData::Unknown(_) if event.source_type.as_deref() == Some("message")
    )));
    assert!(
        !events.iter().any(|event| matches!(
            &event.data,
            p::ActivityData::Unknown(_) if matches!(
                event.source_type.as_deref(),
                Some("response") | Some("queue_update") | Some("extension_ui_request")
            )
        )),
        "protocol records are not Activity"
    );

    // The Summary is the latest assistant message, across turns.
    assert_eq!(summaries(&projected), vec!["BYE"]);
    assert_eq!(facts.model.as_deref(), Some("group/deepseek"));
    // The session id comes from the `get_state` reply.
    assert_eq!(
        facts.session_id.as_deref(),
        Some("01a24fcf-8abe-735a-99b6-64a53747ad2e")
    );
    // Sum of per-message usage across both turns (cacheRead 1536 + 1536 + 1536).
    assert_eq!(
        facts.usage,
        usage(Some(1744), Some(82), Some(4608), Some(0), None)
    );
}

#[test]
fn pi_message_roles_follow_the_native_role_and_the_startup_prompt_is_excluded() {
    // Synthetic Pi-shaped JSONL: the echoed startup prompt (excluded), a streamed assistant
    // reply with text deltas, a later genuine user turn, a system snapshot, and end-only
    // messages that supply the Summary.
    let stream = [
        json!({"type": "session", "version": 3, "id": "s-role", "cwd": "/work"}),
        json!({"type": "agent_start"}),
        json!({"type": "turn_start"}),
        json!({"type": "message_start", "message": {"role": "user"}}),
        json!({"type": "message_update", "message": {"role": "user", "content": [{"type": "text", "text": "Please update notes.txt."}]}}),
        json!({"type": "message_end", "message": {"role": "user", "content": [{"type": "text", "text": "Please update notes.txt."}]}}),
        json!({"type": "message_start", "message": {"role": "assistant"}}),
        json!({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_start", "contentIndex": 0}}),
        json!({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "Drafting "}}),
        json!({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": "the change."}}),
        json!({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_end", "contentIndex": 0, "content": "Drafting the change."}}),
        json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "Drafting the change."}], "model": "pi-synthetic-model", "usage": {"input": 10, "output": 4, "cacheRead": 0, "cacheWrite": 0}}}),
        json!({"type": "turn_end"}),
        json!({"type": "turn_start"}),
        json!({"type": "message_start", "message": {"role": "user"}}),
        json!({"type": "message_end", "message": {"role": "user", "content": [{"type": "text", "text": "Follow-up question."}]}}),
        json!({"type": "message_end", "message": {"role": "system", "content": [{"type": "text", "text": "Context loaded."}]}}),
        json!({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": "All done."}], "model": "pi-synthetic-model"}}),
        json!({"type": "message_end", "message": {"role": "user", "content": [{"type": "text", "text": "Thanks."}]}}),
        json!({"type": "turn_end"}),
        json!({"type": "agent_end", "messages": []}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Pi, &stream);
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

    // The first user message (the startup prompt) is not an Activity item at all.
    assert!(
        !events.iter().any(|event| matches!(
            &event.data,
            p::ActivityData::Message(data) if data.text.contains("Please update")
        )),
        "the echoed startup prompt is excluded"
    );

    // Native text deltas and the final snapshot reuse one key; the running delta and the
    // completed snapshot both carry the assistant role. The tailer keeps one row per key.
    assert_eq!(
        roles("Drafting "),
        vec![p::MessageRole::Assistant],
        "a streamed assistant delta"
    );
    let final_message_text: Vec<_> = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::Message(data) if data.text == "Drafting the change.")
        })
        .collect();
    assert!(!final_message_text.is_empty());
    assert_eq!(
        final_message_text.last().unwrap().status,
        Some(p::ActivityStatus::Completed),
        "the final snapshot supersedes the delta on the same item"
    );
    assert!(
        final_message_text
            .iter()
            .all(|event| event.key == final_message_text[0].key),
        "every observation of one block shares a key"
    );

    // Later genuine user input and the system role keep their native role.
    assert_eq!(roles("Context loaded."), vec![p::MessageRole::System]);
    assert_eq!(roles("Follow-up question."), vec![p::MessageRole::User]);
    assert_eq!(roles("All done."), vec![p::MessageRole::Assistant]);
    assert_eq!(roles("Thanks."), vec![p::MessageRole::User]);

    // Only the latest assistant text is eligible as the Deliverable Summary.
    assert_eq!(summaries(&projected), vec!["All done."]);
}

#[test]
fn unparsable_lines_are_skipped_for_every_harness() {
    let lines = ["", "   ", "not json", "{\"type\":", "null", "[]"];
    for kind in [
        execution::HarnessKind::Claude,
        execution::HarnessKind::Codex,
        execution::HarnessKind::Pi,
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
    let mut parser = ActivityParser::new(execution::HarnessKind::Pi);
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
    let (projected, facts) = parse(execution::HarnessKind::Claude, &stream);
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
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"gpt-1"}}}),
        json!({"method":"item/completed","params":{"item":{"id":"e1","type":"error","message":"bad tool"},"threadId":"th","turnId":"tu"}}),
        json!({"method":"item/completed","params":{"item":{"id":"u1","type":"mystery","payload":1},"threadId":"th","turnId":"tu"}}),
        json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":"failed","items":[],"error":{"message":"turn broke"}}}}),
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":"th","turnId":"tu","tokenUsage":{"total":{"totalTokens":100,"inputTokens":100,"cachedInputTokens":40,"cacheWriteInputTokens":0,"outputTokens":2,"reasoningOutputTokens":1},"last":{"totalTokens":6,"inputTokens":10,"cachedInputTokens":4,"cacheWriteInputTokens":0,"outputTokens":2,"reasoningOutputTokens":1}}}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, facts) = parse(execution::HarnessKind::Codex, &stream);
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
    assert_eq!(facts.model.as_deref(), Some("gpt-1"));
    // Only `last` is counted: non-cached input is 10 - 4.
    assert_eq!(
        facts.usage,
        usage(Some(6), Some(2), Some(4), Some(0), Some(1))
    );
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
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning = events(projected)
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
fn codex_reasoning_has_unknown_duration_and_never_projects_lying_text() {
    let stream = [
        json!({"method":"item/completed","params":{"item":{"id":"r1","type":"reasoning","summary":[{"type":"summary_text","text":"Provider summary"}]},"threadId":"th","turnId":"tu"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Codex, &stream);
    let reasoning = events(projected)
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            // Codex exposes no reasoning duration for an item.
            assert_eq!(data.duration_ms, None);
            // Only the provider's summary text is projected, never verbatim reasoning.
            assert_eq!(data.text, None);
            assert_eq!(data.display_summary.as_deref(), Some("Provider summary"));
        }
        _ => unreachable!(),
    }
}

#[test]
fn codex_reasoning_projects_the_app_server_string_summary_and_never_raw_content() {
    // The app-server `ThreadItem` carries `summary: Array<string>`; `content` is verbatim
    // reasoning. Only the provider's summary is Activity data.
    let stream = [
        json!({"method":"item/completed","params":{"item":{"id":"r2","type":"reasoning","summary":["Plan the change","Then verify it"],"content":["secret raw reasoning"]},"threadId":"th","turnId":"tu"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Codex, &stream);
    let reasoning = events(projected)
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            assert_eq!(data.status, p::ActivityStatus::Completed);
            assert_eq!(data.text, None);
            assert_eq!(
                data.display_summary.as_deref(),
                Some("Plan the change\nThen verify it")
            );
        }
        _ => unreachable!(),
    }
    let serialized = serde_json::to_string(&reasoning.data).unwrap();
    assert!(!serialized.contains("secret raw reasoning"), "{serialized}");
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
    let (projected, _) = parse(execution::HarnessKind::Claude, raw);
    let reasoning: Vec<_> = events(projected)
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
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("events.jsonl");
    std::fs::write(&path, raw.as_bytes()).unwrap();
    let archive = execution::compress_events(&path).unwrap();
    assert_eq!(archive.raw_length, raw.len() as u64);
    assert_eq!(archive.raw_sha256, p::sha256_hex(raw.as_bytes()));
    let mut decompressed = Vec::new();
    flate2::read::GzDecoder::new(archive.compressed.as_slice())
        .read_to_end(&mut decompressed)
        .unwrap();
    assert_eq!(decompressed, raw.as_bytes());
}

#[test]
fn claude_thinking_text_is_bounded_with_an_explicit_truncation_marker() {
    const LIMIT: usize = 64 * 1024;
    let oversized = format!("{}{}", "x".repeat(LIMIT), "overflow");
    let stream = json!({"type":"assistant","message":{"content":[{
        "type":"thinking","thinking":oversized
    }]},"uuid":"u1"})
    .to_string();
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning = events(projected)
        .into_iter()
        .find(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .expect("a reasoning item");
    match &reasoning.data {
        p::ActivityData::Reasoning(data) => {
            let text = data.text.as_deref().expect("bounded thinking text");
            assert!(
                text.len() <= LIMIT,
                "the stored field respects the 64 KiB bound"
            );
            let marker_start = text.rfind("…[truncated ").expect("an explicit marker");
            let kept = &text[..marker_start];
            assert!(
                kept.chars().all(|character| character == 'x'),
                "keeps a prefix of the emitted text"
            );
            let omitted = oversized.len() - kept.len();
            assert!(
                text.ends_with(&format!("…[truncated {omitted} bytes]")),
                "{text:?}"
            );
        }
        _ => unreachable!(),
    }
}

#[test]
fn claude_summary_only_thinking_never_becomes_emitted_text() {
    let stream = json!({"type":"assistant","message":{"content":[{
        "type":"thinking","summary":"Provider-designated summary"
    }]},"uuid":"u1"})
    .to_string();
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let reasoning = events(projected)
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
fn pi_thinking_without_a_designated_summary_projects_no_display_text() {
    let stream = [
        json!({"type":"message_start","message":{"role":"assistant","content":[]}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_delta","contentIndex":0,"delta":"secret raw reasoning"}}),
        json!({"type":"message_update","assistantMessageEvent":{"type":"thinking_end","contentIndex":0,"content":"secret raw reasoning"}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"thinking","thinking":"secret raw reasoning"}],"stopReason":"stop"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Pi, &stream);
    let reasoning: Vec<_> = events(projected)
        .into_iter()
        .filter(|event| matches!(event.data, p::ActivityData::Reasoning(_)))
        .collect();
    assert!(!reasoning.is_empty(), "the emitted block is visible");
    for event in &reasoning {
        match &event.data {
            p::ActivityData::Reasoning(data) => {
                assert_eq!(data.text, None);
                assert_eq!(data.display_summary, None);
            }
            _ => unreachable!(),
        }
        let serialized = serde_json::to_string(&event.data).unwrap();
        assert!(!serialized.contains("secret raw reasoning"), "{serialized}");
    }
}

#[test]
fn a_stream_without_a_reasoning_block_projects_no_reasoning_item() {
    let stream = [
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"DONE"}]},"uuid":"u1"}),
        json!({"type":"result","subtype":"success","is_error":false,"result":"DONE"}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    assert!(events(projected)
        .iter()
        .all(|event| !matches!(event.data, p::ActivityData::Reasoning(_))));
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
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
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
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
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
    let _ = parse(execution::HarnessKind::Claude, &body);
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
    let (projected, _) = parse(execution::HarnessKind::Pi, &stream);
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
    let (projected, _) = parse(execution::HarnessKind::Claude, &stream);
    let messages: Vec<_> = events(projected)
        .into_iter()
        .filter(|event| matches!(event.data, p::ActivityData::Message(_)))
        .collect();
    assert_eq!(messages.len(), 2, "keyless observations are never merged");
    assert!(messages.iter().all(|event| event.key.is_none()));
}

// ---------------------------------------------------------------------------
// Protocol control is never Activity and never counted as `unknown`.
// ---------------------------------------------------------------------------

fn assert_no_control_activity(events: &[ActivityEvent]) {
    for event in events {
        if let p::ActivityData::Unknown(_) = event.data {
            let source = event.source_type.as_deref().unwrap_or("");
            assert!(
                !source.starts_with("control")
                    && source != "response"
                    && source != "queue_update"
                    && source != "extension_ui_request"
                    && !source.starts_with("item/")
                    && source != "thread/status/changed",
                "protocol record became an unknown Activity item: {event:?}"
            );
        }
    }
}

#[test]
fn pi_protocol_records_supply_facts_but_never_become_activity() {
    let stream = [
        json!({"type": "response", "id": "p1", "command": "prompt", "success": true,
               "data": {"disposition": "started"}}),
        json!({"type": "queue_update", "steering": [], "followUp": ["more"]}),
        json!({"type": "extension_ui_request", "id": "u1", "method": "select"}),
        json!({"type": "response", "id": "p2", "command": "get_state", "success": true,
               "data": {"model": {"id": "group/deepseek"}, "sessionId": "session-42"}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, facts) = parse(execution::HarnessKind::Pi, &stream);
    let events = events(projected);
    assert_no_control_activity(&events);
    assert_eq!(
        facts.session_id.as_deref(),
        Some("session-42"),
        "a get_state reply supplies the session id"
    );
    assert_eq!(facts.model.as_deref(), Some("group/deepseek"));
    // Opening the session is a lifecycle item, not a fabricated tool/message.
    assert!(events
        .iter()
        .all(|event| matches!(event.data, p::ActivityData::Lifecycle(_))));
}

#[test]
fn codex_responses_and_server_requests_never_become_activity() {
    let stream = [
        json!({"id": 1, "result": {"userAgent": "codex-cli/0.172.0"}}),
        json!({"id": 2, "result": {"thread": {"id": "th", "model": "gpt-1"}, "model": "gpt-1"}}),
        json!({"id": 3, "result": {"turn": {"id": "tu", "status": "inProgress"}}}),
        // A server-to-client request has an id and a method but no result.
        json!({"id": 4, "method": "item/tool/requestUserInput", "params": {"threadId": "th"}}),
        json!({"method": "thread/status/changed", "params": {"threadId": "th", "status": {"type": "idle"}}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (projected, facts) = parse(execution::HarnessKind::Codex, &stream);
    let events = events(projected);
    assert_no_control_activity(&events);
    assert!(events.is_empty(), "no Activity from protocol records");
    assert_eq!(facts.session_id.as_deref(), Some("th"));
    assert_eq!(facts.model.as_deref(), Some("gpt-1"));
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
    let (projected, facts) = parse(execution::HarnessKind::Claude, &stream);
    let events = events(projected);
    assert_no_control_activity(&events);
    assert!(events.is_empty(), "no Activity from protocol records");
    assert_eq!(facts, RunFacts::default());
}

/// `thread/resume` re-announces the resumed thread's latest usage under the earlier Task's
/// turn before this Task starts its own; only this Task's turns count (real Codex 0.172.0
/// capture, Issue #197 acceptance).
#[test]
fn codex_resume_replay_of_an_earlier_turn_usage_is_not_this_tasks_usage() {
    let usage_record = |turn: &str, input: u64, cached: u64, output: u64| {
        json!({"method":"thread/tokenUsage/updated","params":{"threadId":"th","turnId":turn,"tokenUsage":{
            "total":{"totalTokens":0,"inputTokens":0,"cachedInputTokens":0,"cacheWriteInputTokens":0,"outputTokens":0,"reasoningOutputTokens":0},
            "last":{"totalTokens":input + output,"inputTokens":input,"cachedInputTokens":cached,"cacheWriteInputTokens":0,"outputTokens":output,"reasoningOutputTokens":0}}}})
    };
    let stream = [
        json!({"id":2,"result":{"thread":{"id":"th","model":"m"}}}),
        // Replayed by `thread/resume`: the earlier Task's last turn.
        usage_record("earlier", 15093, 0, 290),
        json!({"id":3,"result":{"turn":{"id":"mine","status":"inProgress","items":[]}}}),
        json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"mine","status":"inProgress","items":[]}}}),
        usage_record("mine", 16701, 14976, 96),
        json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"mine","status":"completed","items":[]}}}),
    ]
    .iter()
    .map(ToString::to_string)
    .collect::<Vec<_>>()
    .join("\n");
    let (_, facts) = parse(execution::HarnessKind::Codex, &stream);
    assert_eq!(
        facts.usage,
        usage(Some(16701 - 14976), Some(96), Some(14976), Some(0), Some(0))
    );
}

#[test]
fn codex_run_facts_follow_only_the_opened_thread() {
    let lines = [
        json!({"id": 2, "result": {"thread": {"id": "th_main", "model": "m-main"}}}),
        json!({"method": "thread/started", "params": {"thread": {"id": "th_main"}}}),
        json!({"method": "turn/started", "params": {"threadId": "th_main", "turn": {"id": "tu1"}}}),
        // A nested agent opens its own thread inside the turn.
        json!({"method": "thread/started", "params": {"thread": {"id": "th_sub", "model": "m-sub"}}}),
        json!({"method": "turn/started", "params": {"threadId": "th_sub", "turn": {"id": "tu9"}}}),
        json!({"method": "item/completed", "params": {"threadId": "th_sub", "turnId": "tu9",
            "item": {"type": "agentMessage", "id": "sub_msg", "text": "nested"}}}),
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": "th_sub",
            "tokenUsage": {"last": {"inputTokens": 500, "outputTokens": 50}}}}),
        json!({"method": "thread/tokenUsage/updated", "params": {"threadId": "th_main",
            "tokenUsage": {"last": {"inputTokens": 10, "outputTokens": 2}}}}),
        json!({"method": "item/completed", "params": {"threadId": "th_main", "turnId": "tu1",
            "item": {"type": "agentMessage", "id": "main_msg", "text": "DONE"}}}),
    ]
    .map(|line| line.to_string())
    .join("\n");
    let (projected, facts) = parse(execution::HarnessKind::Codex, &lines);
    assert_eq!(facts.session_id.as_deref(), Some("th_main"));
    assert_eq!(facts.model.as_deref(), Some("m-main"));
    assert_eq!(
        facts.usage.input_tokens,
        Some(10),
        "only this thread's usage"
    );
    assert_eq!(facts.usage.output_tokens, Some(2));
    let events = events(projected);
    let turn_starts = events
        .iter()
        .filter(|event| {
            matches!(&event.data, p::ActivityData::Lifecycle(data)
                if data.scope == p::LifecycleScope::Turn && data.phase == p::LifecyclePhase::Start)
        })
        .count();
    assert_eq!(turn_starts, 1, "the nested turn is not this run's");
    let texts: Vec<_> = events
        .iter()
        .filter_map(|event| match &event.data {
            p::ActivityData::Message(data) => Some(data.text.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["DONE".to_owned()]);
}
