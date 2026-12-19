//! Harness stdout parsers: Claude Code, Codex, Pi, and ACP JSONL normalize into the shared
//! typed Activity events plus run facts, and malformed input is skipped rather than fatal.
//!
//! The tests are grouped by Harness and by cross-Harness responsibility. `support` holds the
//! retained captures and the shared projections; production code lives elsewhere.

#[path = "activity_test/support.rs"]
mod support;

#[path = "activity_test/claude.rs"]
mod claude;
#[path = "activity_test/claude_events.rs"]
mod claude_events;
#[path = "activity_test/codex.rs"]
mod codex;
#[path = "activity_test/codex_tools.rs"]
mod codex_tools;
#[path = "activity_test/pi.rs"]
mod pi;

#[path = "activity_test/acp.rs"]
mod acp;
#[path = "activity_test/category.rs"]
mod category;
#[path = "activity_test/pi_outcome.rs"]
mod pi_outcome;
#[path = "activity_test/shared.rs"]
mod shared;

use protocol as p;
use serde_json::json;

use support::parse;

#[test]
fn unparsable_lines_are_skipped_for_every_harness() {
    let lines = ["", "   ", "not json", "{\"type\":", "null", "[]"];
    for kind in [
        execution::HarnessKind::Claude,
        execution::HarnessKind::Codex,
        execution::HarnessKind::Pi,
        execution::HarnessKind::Acp,
    ] {
        let mut parser = execution::ActivityParser::new(kind);
        for line in lines {
            assert!(
                parser.push_line(line).is_empty(),
                "{kind:?} emitted activity for {line:?}"
            );
        }
        assert_eq!(parser.facts(), &execution::RunFacts::default());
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
    let (events, _) = parse(execution::HarnessKind::Claude, &stream);
    assert!(events
        .iter()
        .all(|event| !matches!(event.data, p::ActivityData::Reasoning(_))));
}

#[test]
fn facts_accumulate_incrementally() {
    let mut parser = execution::ActivityParser::new(execution::HarnessKind::Pi);
    assert_eq!(
        parser.push_line(r#"{"type":"session","id":"s1"}"#).len(),
        1,
        "the session record opens one Session lifecycle item"
    );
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
    let events = parser.push_line(&assistant.to_string());
    assert!(matches!(
        &events[0].data,
        p::ActivityData::Message(data) if data.text == "working"
    ));
    assert_eq!(parser.facts().model.as_deref(), Some("m1"));
}
