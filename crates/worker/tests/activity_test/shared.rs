//! Cross-Harness parser tests: the final-turn outcome matrix for every Harness, the shared
//! control-record assertion, and read-only fixture replay.

use execution::{ActivityEvent, HarnessKind};
use protocol as p;
use serde_json::json;

use super::support::{assert_archive_roundtrip, outcome, parse, private_tempdir, stream, CLAUDE};

/// Protocol/control records never surface as `unknown` Activity for any Harness.
pub(super) fn assert_no_control_activity(events: &[ActivityEvent]) {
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
fn replaying_a_retained_fixture_never_mutates_its_bytes() {
    let temp = private_tempdir();
    let path = temp.path().join("claude.jsonl");
    protocol::write_private_file_atomic(&path, CLAUDE.as_bytes()).unwrap();
    let before = std::fs::read(&path).unwrap();
    let body = String::from_utf8(before.clone()).unwrap();
    let _ = parse(HarnessKind::Claude, &body);
    let after = std::fs::read(&path).unwrap();
    assert_eq!(before, after, "read-only replay preserves the raw bytes");
    assert_archive_roundtrip(&path, CLAUDE);
}

#[test]
fn claude_ordinary_completion_reports_completed() {
    let records = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"hi"}]},"uuid":"u1"}),
        json!({"type":"result","subtype":"success","is_error":false,"stop_reason":"end_turn",
               "terminal_reason":"completed","result":"hi","session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &records),
        Some(p::RunEndOutcome::Completed)
    );
}

#[test]
fn claude_provider_failure_after_retries_is_failed_even_when_subtype_says_success() {
    // 2.1.336 reports a provider failure with `subtype: "success"`; only `is_error` and
    // `terminal_reason` are authoritative.
    let records = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"api_retry","attempt":9,"max_retries":9,"error_status":429,"error":"rate_limit"}),
        json!({"type":"result","subtype":"success","is_error":true,"terminal_reason":"api_error",
               "api_error_status":429,"api_error_type":"rate_limit_error","result":"API Error","session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &records),
        Some(p::RunEndOutcome::Failed)
    );
}

#[test]
fn claude_explicit_interruption_is_interrupted() {
    let records = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"working"}]},"uuid":"u1"}),
        json!({"type":"result","subtype":"error_during_execution","is_error":true,
               "terminal_reason":"aborted_streaming","result":null,"session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &records),
        Some(p::RunEndOutcome::Interrupted)
    );
}

#[test]
fn claude_intermediate_provider_error_then_success_is_completed() {
    let records = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"system","subtype":"api_retry","attempt":1,"max_retries":9,"error_status":429,"error":"rate_limit"}),
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"recovered"}]},"uuid":"u1"}),
        json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed",
               "result":"recovered","session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &records),
        Some(p::RunEndOutcome::Completed)
    );
}

#[test]
fn claude_failed_tool_followed_by_a_normal_result_is_completed() {
    let records = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"false"}}]},"uuid":"u1"}),
        json!({"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":true,"content":"Exit code 7"}]},"uuid":"u2"}),
        json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed",
               "result":"done","session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &records),
        Some(p::RunEndOutcome::Completed)
    );
}

#[test]
fn claude_a_later_failed_turn_supersedes_an_earlier_completed_one() {
    let records = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed","result":"one","session_id":"s"}),
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"result","subtype":"success","is_error":true,"terminal_reason":"api_error","api_error_status":400,"result":"two","session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &records),
        Some(p::RunEndOutcome::Failed)
    );
}

#[test]
fn claude_an_open_final_turn_clears_an_earlier_completed_outcome() {
    // The second turn started (its init arrived) but wrote no `result` before handling ended.
    let records = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":"completed","result":"one","session_id":"s"}),
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
    ];
    assert_eq!(outcome(HarnessKind::Claude, &records), None);
}

#[test]
fn claude_unrecognized_terminal_reason_with_an_error_falls_back_to_failed() {
    let records = [
        json!({"type":"result","subtype":"success","is_error":true,"terminal_reason":"mystery_reason","session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &records),
        Some(p::RunEndOutcome::Failed)
    );
}

#[test]
fn claude_unrecognized_terminal_reason_without_an_error_is_unknown() {
    let records = [
        json!({"type":"result","subtype":"success","is_error":false,"terminal_reason":"mystery_reason","session_id":"s"}),
    ];
    assert_eq!(outcome(HarnessKind::Claude, &records), None);
}

#[test]
fn claude_an_error_flag_wins_over_a_contradictory_completed_reason() {
    let records = [
        json!({"type":"result","subtype":"success","is_error":true,"terminal_reason":"completed","session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &records),
        Some(p::RunEndOutcome::Failed)
    );
}

#[test]
fn claude_a_missing_terminal_reason_falls_back_to_the_error_flag() {
    let completed =
        [json!({"type":"result","subtype":"success","is_error":false,"session_id":"s"})];
    assert_eq!(
        outcome(HarnessKind::Claude, &completed),
        Some(p::RunEndOutcome::Completed)
    );
    let failed = [
        json!({"type":"result","subtype":"error_during_execution","is_error":true,"session_id":"s"}),
    ];
    assert_eq!(
        outcome(HarnessKind::Claude, &failed),
        Some(p::RunEndOutcome::Failed)
    );
}

#[test]
fn codex_turn_statuses_map_to_completed_failed_and_interrupted() {
    let turn = |status: &str| json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":status,"items":[],"error":null}}});
    for (status, expected) in [
        ("completed", Some(p::RunEndOutcome::Completed)),
        ("failed", Some(p::RunEndOutcome::Failed)),
        ("interrupted", Some(p::RunEndOutcome::Interrupted)),
    ] {
        let records = [
            json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
            turn(status),
        ];
        assert_eq!(outcome(HarnessKind::Codex, &records), expected, "{status}");
    }
}

#[test]
fn codex_reconnecting_errors_then_a_completed_turn_is_completed() {
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"tu","status":"inProgress","items":[]}}}),
        json!({"method":"error","params":{"error":{"message":"Reconnecting... 1/5"},"willRetry":true,"threadId":"th","turnId":"tu"}}),
        json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":"completed","items":[],"error":null}}}),
    ];
    assert_eq!(
        outcome(HarnessKind::Codex, &records),
        Some(p::RunEndOutcome::Completed)
    );
}

#[test]
fn codex_final_failed_turn_after_a_completed_one_is_failed() {
    let completed = json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"t1","status":"completed","items":[],"error":null}}});
    let failed = json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"t2","status":"failed","items":[],"error":{"message":"rate limited"}}}});
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        completed,
        json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"t2","status":"inProgress","items":[]}}}),
        failed,
    ];
    assert_eq!(
        outcome(HarnessKind::Codex, &records),
        Some(p::RunEndOutcome::Failed)
    );
}

#[test]
fn codex_an_open_final_turn_clears_an_earlier_completed_outcome() {
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"turn/completed","params":{"threadId":"th","turn":{"id":"t1","status":"completed","items":[],"error":null}}}),
        json!({"method":"turn/started","params":{"threadId":"th","turn":{"id":"t2","status":"inProgress","items":[]}}}),
    ];
    assert_eq!(outcome(HarnessKind::Codex, &records), None);
}

#[test]
fn codex_an_accepted_turn_without_a_completion_is_unknown() {
    // The `turn/start` reply accepted a turn; the stream then ended before `turn/completed`.
    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"id":9,"result":{"turn":{"id":"tu","status":"inProgress","items":[]}}}),
    ];
    assert_eq!(outcome(HarnessKind::Codex, &records), None);
}

#[test]
fn native_timestamps_are_not_invented_when_the_source_omits_them() {
    let records = [
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"pi"}]}}),
    ];
    let (pi, _) = parse(HarnessKind::Pi, &stream(&records));
    assert!(pi.iter().all(|event| event.timestamp_ms.is_none()));

    let records = [
        json!({"type":"assistant","message":{"content":[{"type":"text","text":"claude"}]},"uuid":"u1"}),
    ];
    let (claude, _) = parse(HarnessKind::Claude, &stream(&records));
    assert!(claude.iter().all(|event| event.timestamp_ms.is_none()));

    let records = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/started","params":{"threadId":"th","turnId":"t1",
            "item":{"id":"m1","type":"agentMessage","text":"codex"}}}),
    ];
    let (codex, _) = parse(HarnessKind::Codex, &stream(&records));
    assert!(codex.iter().all(|event| event.timestamp_ms.is_none()));
}

#[test]
fn oversized_tool_output_is_head_tail_bounded_for_every_harness() {
    use protocol::ActivityData;

    let oversized = format!("HEAD{}TAIL", "x".repeat(100 * 1024));
    let original_len = oversized.len() as u64;
    let claude = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"assistant","uuid":"a1","message":{"content":[
            {"type":"tool_use","id":"t1","name":"Bash","input":{"command":"big"}}
        ]}}),
        json!({"type":"user","uuid":"u1","message":{"content":[
            {"type":"tool_result","tool_use_id":"t1","content":oversized,"is_error":false}
        ]}}),
    ];
    let codex = [
        json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}),
        json!({"method":"item/completed","params":{"threadId":"th","turnId":"tu",
            "item":{"id":"c1","type":"commandExecution","command":"big","status":"completed",
                "aggregatedOutput":oversized,"exitCode":0,"durationMs":3}}}),
    ];
    let pi = [
        json!({"type":"session","id":"s"}),
        json!({"type":"tool_execution_start","toolCallId":"t1","toolName":"bash",
            "args":{"command":"big"}}),
        json!({"type":"tool_execution_end","toolCallId":"t1","toolName":"bash",
            "args":{"command":"big"},"result":{"content":[{"type":"text","text":oversized}]},
            "isError":false,"durationMs":3}),
    ];
    let cases = [
        (HarnessKind::Claude, &claude[..]),
        (HarnessKind::Codex, &codex[..]),
        (HarnessKind::Pi, &pi[..]),
    ];
    for (kind, records) in cases {
        let (events, _) = parse(kind, &stream(records));
        let data = events
            .iter()
            .find_map(|event| match &event.data {
                ActivityData::ToolCall(data)
                    if data.status == protocol::ActivityStatus::Completed =>
                {
                    Some(data)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("{kind:?}: completed tool call"));
        let output = data.output.as_deref().expect("output preview");
        assert!(
            output.len() <= protocol::MAX_TOOL_OUTPUT_PREVIEW_BYTES,
            "{kind:?}: {} bytes",
            output.len()
        );
        assert!(output.starts_with("HEAD"), "{kind:?}: {output:?}");
        assert!(output.ends_with("TAIL"), "{kind:?}: {output:?}");
        assert!(output.contains("\n... [truncated "), "{kind:?}");
        assert_eq!(data.truncated, Some(true), "{kind:?}");
        assert_eq!(data.original_bytes, Some(original_len), "{kind:?}");
    }
}

#[test]
fn plain_per_step_lifecycle_is_filtered_while_round_level_boundaries_remain() {
    use protocol::{ActivityData, LifecyclePhase, LifecycleScope};

    let lifecycle = |events: &[ActivityEvent], scope, phase| {
        events
            .iter()
            .filter(|event| {
                matches!(&event.data, ActivityData::Lifecycle(data)
                    if data.scope == scope && data.phase == phase)
            })
            .count()
    };

    // Claude: repeated init/result pairs produce only one Task-level Session start; failed
    // turn ends with a substantive reason stay visible.
    let mut records = Vec::new();
    for i in 0..10 {
        records.push(json!({"type":"system","subtype":"init","model":"m","session_id":"s"}));
        records.push(json!({"type":"result","subtype":"success","is_error":false,
            "terminal_reason":"completed","result":"ok","session_id":"s"}));
        let _ = i;
    }
    records.push(json!({"type":"system","subtype":"init","model":"m","session_id":"s"}));
    records.push(
        json!({"type":"result","subtype":"error_during_execution","is_error":true,
        "terminal_reason":"api_error","result":"failed","session_id":"s"}),
    );
    let (events, _) = parse(HarnessKind::Claude, &stream(&records));
    assert_eq!(
        lifecycle(&events, LifecycleScope::Session, LifecyclePhase::Start),
        1
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Turn, LifecyclePhase::Start),
        0
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Turn, LifecyclePhase::End),
        1
    );

    // Codex: plain completed turns are filtered; a failed turn's ending is retained.
    let mut records = Vec::new();
    records.push(json!({"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}));
    for i in 0..10 {
        records.push(json!({"method":"turn/started","params":{"threadId":"th",
            "turn":{"id":format!("t{i}"),"status":"inProgress","items":[]}}}));
        records.push(json!({"method":"turn/completed","params":{"threadId":"th",
            "turn":{"id":format!("t{i}"),"status":"completed","items":[]}}}));
    }
    records.push(json!({"method":"turn/started","params":{"threadId":"th",
        "turn":{"id":"bad","status":"inProgress","items":[]}}}));
    records.push(json!({"method":"turn/completed","params":{"threadId":"th",
        "turn":{"id":"bad","status":"failed","items":[]}}}));
    let (events, _) = parse(HarnessKind::Codex, &stream(&records));
    assert_eq!(
        lifecycle(&events, LifecycleScope::Session, LifecyclePhase::Start),
        1
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Turn, LifecyclePhase::Start),
        0
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Turn, LifecyclePhase::End),
        1
    );

    // Pi: many LLM-step Turn boundaries collapse away while Agent/Settled boundaries stay.
    let mut records = Vec::new();
    records.push(json!({"type":"session","id":"s"}));
    records.push(json!({"type":"agent_start"}));
    for _ in 0..10 {
        records.push(json!({"type":"turn_start"}));
        records.push(json!({"type":"turn_end"}));
    }
    records.push(json!({"type":"agent_end"}));
    records.push(json!({"type":"agent_settled","aborted":false}));
    let (events, _) = parse(HarnessKind::Pi, &stream(&records));
    assert_eq!(
        lifecycle(&events, LifecycleScope::Session, LifecyclePhase::Start),
        1
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Turn, LifecyclePhase::Start),
        0
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Turn, LifecyclePhase::End),
        0
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Agent, LifecyclePhase::Start),
        1
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Agent, LifecyclePhase::End),
        1
    );
    assert_eq!(
        lifecycle(&events, LifecycleScope::Agent, LifecyclePhase::Settled),
        1
    );
}

#[test]
fn claude_authoritative_failure_keeps_the_turn_end_boundary() {
    use protocol::{ActivityData, LifecyclePhase, LifecycleScope, RunEndOutcome};

    let failure_results = [
        json!({"type":"result","subtype":"success","is_error":true,
            "terminal_reason":"completed","result":"failed","session_id":"s"}),
        json!({"type":"result","subtype":"success","is_error":false,
            "stop_reason":"end_turn","terminal_reason":"api_error",
            "result":"failed","session_id":"s"}),
    ];
    for result in failure_results {
        let records = [
            json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
            result,
        ];
        let (events, facts) = parse(HarnessKind::Claude, &stream(&records));
        let ends: Vec<_> = events
            .iter()
            .filter_map(|event| match &event.data {
                ActivityData::Lifecycle(data)
                    if data.scope == LifecycleScope::Turn && data.phase == LifecyclePhase::End =>
                {
                    Some(data)
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            ends.len(),
            1,
            "an explicitly failed turn keeps its Turn End boundary"
        );
        assert_eq!(ends[0].stop_reason.as_deref(), Some("failed"));
        assert_eq!(facts.end_outcome, Some(RunEndOutcome::Failed));
    }
}

#[test]
fn pi_turn_end_projects_failed_and_aborted_final_stops() {
    use protocol::{ActivityData, LifecyclePhase, LifecycleScope};

    for (stop_reason, expected, expected_aborted) in [
        ("error", "failed", None),
        ("aborted", "interrupted", Some(true)),
    ] {
        let records = [
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"message_end","message":{
                "role":"assistant",
                "content":[{"type":"text","text":"x"}],
                "stopReason":stop_reason
            }}),
            json!({"type":"turn_end"}),
        ];
        let (events, _) = parse(HarnessKind::Pi, &stream(&records));
        let ends: Vec<_> = events
            .iter()
            .filter_map(|event| match &event.data {
                ActivityData::Lifecycle(data)
                    if data.scope == LifecycleScope::Turn && data.phase == LifecyclePhase::End =>
                {
                    Some(data)
                }
                _ => None,
            })
            .collect();
        assert_eq!(ends.len(), 1, "{stop_reason}: Turn End must survive");
        assert_eq!(ends[0].stop_reason.as_deref(), Some(expected));
        assert_eq!(ends[0].aborted, expected_aborted);
    }

    // A normal completed turn and an intermediate toolUse step still filter as plain steps.
    for stop_reason in ["stop", "toolUse", "pending"] {
        let records = [
            json!({"type":"message_start","message":{"role":"assistant"}}),
            json!({"type":"message_end","message":{
                "role":"assistant",
                "content":[{"type":"text","text":"x"}],
                "stopReason":stop_reason
            }}),
            json!({"type":"turn_end"}),
        ];
        let (events, _) = parse(HarnessKind::Pi, &stream(&records));
        assert!(
            events.iter().all(|event| !matches!(
                &event.data,
                ActivityData::Lifecycle(data)
                    if data.scope == LifecycleScope::Turn
                        && data.phase == LifecyclePhase::End
            )),
            "{stop_reason}: plain Turn End must stay filtered"
        );
    }
}

#[test]
fn claude_preserves_native_non_success_stop_reasons_over_the_canonical_outcome() {
    use protocol::{ActivityData, LifecyclePhase, LifecycleScope, RunEndOutcome};

    let results = [
        json!({"type":"result","subtype":"success","is_error":false,
            "stop_reason":"max_tokens","result":"cut","session_id":"s"}),
        json!({"type":"result","subtype":"success","is_error":false,
            "stop_reason":"max_tokens","terminal_reason":"completed",
            "result":"cut","session_id":"s"}),
    ];
    for result in results {
        let records = [
            json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
            result,
        ];
        let (events, facts) = parse(HarnessKind::Claude, &stream(&records));
        let ends: Vec<_> = events
            .iter()
            .filter_map(|event| match &event.data {
                ActivityData::Lifecycle(data)
                    if data.scope == LifecycleScope::Turn && data.phase == LifecyclePhase::End =>
                {
                    Some(data)
                }
                _ => None,
            })
            .collect();
        assert_eq!(ends.len(), 1, "max_tokens Turn End must stay visible");
        assert_eq!(ends[0].stop_reason.as_deref(), Some("max_tokens"));
        assert_eq!(facts.end_outcome, Some(RunEndOutcome::Completed));
    }

    // An unrecognized terminal reason without an error is unknown, not completed.
    let records = [
        json!({"type":"system","subtype":"init","model":"m","session_id":"s"}),
        json!({"type":"result","subtype":"success","is_error":false,
            "stop_reason":"end_turn","terminal_reason":"mystery_reason",
            "result":"x","session_id":"s"}),
    ];
    let (events, facts) = parse(HarnessKind::Claude, &stream(&records));
    assert!(events.iter().any(|event| matches!(
        &event.data,
        ActivityData::Lifecycle(data)
            if data.scope == LifecycleScope::Turn
                && data.phase == LifecyclePhase::End
                && data.stop_reason.as_deref() == Some("unknown")
    )));
    assert_eq!(facts.end_outcome, None);
}
