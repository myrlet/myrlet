//! Pi final-turn outcome: only a recognized terminal assistant `stopReason` from the current
//! turn, plus `agent_settled`, may report Completed/Failed/Interrupted; any other final turn
//! stays absent so an earlier turn's outcome is never inherited.

use protocol as p;
use serde_json::json;

use super::support::{outcome, pi_message};

#[test]
fn pi_settlement_outcome_distinguishes_completion_failure_and_abort() {
    // A settled failed run (`aborted: false`, last `stopReason: "error"`) is a failure, never a
    // completion.
    let completed = [
        json!({"type":"agent_start"}),
        pi_message("stop", None),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(
        outcome(execution::HarnessKind::Pi, &completed),
        Some(p::RunEndOutcome::Completed)
    );

    let failed = [
        json!({"type":"agent_start"}),
        pi_message("error", Some("mock rate limit: retries exhausted")),
        json!({"type":"auto_retry_end","success":false,"attempt":3,"finalError":"mock rate limit"}),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(
        outcome(execution::HarnessKind::Pi, &failed),
        Some(p::RunEndOutcome::Failed)
    );

    let aborted = [
        json!({"type":"agent_start"}),
        pi_message("aborted", Some("Request aborted")),
        json!({"type":"agent_settled","aborted":true}),
    ];
    assert_eq!(
        outcome(execution::HarnessKind::Pi, &aborted),
        Some(p::RunEndOutcome::Interrupted)
    );
}

#[test]
fn pi_a_recovered_retry_is_completed() {
    let records = [
        json!({"type":"agent_start"}),
        pi_message("error", Some("mock transient rate limit")),
        json!({"type":"auto_retry_start","attempt":1,"maxAttempts":3,"errorMessage":"mock transient rate limit"}),
        json!({"type":"agent_start"}),
        pi_message("stop", None),
        json!({"type":"auto_retry_end","success":true,"attempt":1}),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(
        outcome(execution::HarnessKind::Pi, &records),
        Some(p::RunEndOutcome::Completed)
    );
}

#[test]
fn pi_an_open_run_at_handling_end_clears_an_earlier_outcome() {
    // A second agent run started but never settled before the stream ended.
    let records = [
        json!({"type":"agent_start"}),
        pi_message("stop", None),
        json!({"type":"agent_settled","aborted":false}),
        json!({"type":"agent_start"}),
        json!({"type":"message_start","message":{"role":"assistant","content":[],"stopReason":"pending"}}),
    ];
    assert_eq!(outcome(execution::HarnessKind::Pi, &records), None);
}

#[test]
fn pi_an_aborted_stop_reason_is_interrupted_even_without_the_settled_flag() {
    let records = [
        json!({"type":"agent_start"}),
        pi_message("aborted", Some("Request aborted")),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(
        outcome(execution::HarnessKind::Pi, &records),
        Some(p::RunEndOutcome::Interrupted)
    );
}

#[test]
fn pi_a_settled_turn_without_a_final_stop_reason_is_unknown() {
    // The run settled but the final assistant record carried no `stopReason` at all; the
    // settlement alone must not claim an ordinary completion.
    let records = [
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"x"}]}}),
        json!({"type":"turn_end"}),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(outcome(execution::HarnessKind::Pi, &records), None);
}

#[test]
fn pi_an_unrecognized_final_stop_reason_is_unknown() {
    // A `stopReason` outside the recognized terminal vocabulary (and no explicit abort) is
    // inconclusive: it is neither a completion nor a failure.
    let records = [
        json!({"type":"agent_start"}),
        pi_message("mystery_reason", None),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(outcome(execution::HarnessKind::Pi, &records), None);
}

#[test]
fn pi_a_second_inconclusive_turn_does_not_inherit_a_completed_first_turn() {
    // Turn 1 completed cleanly; turn 2 starts, has no recognized terminal `stopReason`, and
    // settles. The earlier completion must not stand.
    let records = [
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        pi_message("stop", None),
        json!({"type":"turn_end"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_start","message":{"role":"assistant","content":[],"stopReason":"pending"}}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"x"}],"stopReason":"pending"}}),
        json!({"type":"turn_end"}),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(outcome(execution::HarnessKind::Pi, &records), None);
}

#[test]
fn pi_an_explicit_abort_stays_interrupted_even_without_a_stop_reason() {
    // The native `aborted` flag alone is conclusive interruption evidence.
    let records = [
        json!({"type":"agent_start"}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"x"}]}}),
        json!({"type":"agent_settled","aborted":true}),
    ];
    assert_eq!(
        outcome(execution::HarnessKind::Pi, &records),
        Some(p::RunEndOutcome::Interrupted)
    );
}

#[test]
fn pi_a_retried_turn_does_not_inherit_the_failed_attempt_stop_reason() {
    // The first attempt's `error` stop belongs to the attempt the retry superseded; the
    // second run's inconclusive stop must not be reported as a failure.
    let records = [
        json!({"type":"agent_start"}),
        pi_message("error", Some("mock transient rate limit")),
        json!({"type":"auto_retry_start","attempt":1,"maxAttempts":3,"errorMessage":"mock transient rate limit"}),
        json!({"type":"agent_start"}),
        json!({"type":"turn_start"}),
        json!({"type":"message_end","message":{"role":"assistant","content":[{"type":"text","text":"x"}],"stopReason":"pending"}}),
        json!({"type":"turn_end"}),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(outcome(execution::HarnessKind::Pi, &records), None);
}

#[test]
fn pi_a_new_turn_clears_terminal_evidence_without_a_new_message_end() {
    // The final assistant record of the first turn said `error`. A later turn starts and the
    // run settles without any further assistant message, so only the explicit turn reset can
    // make the outcome inconclusive. (A later message_end would clear it independently and
    // would not prove the reset exists.)
    let records = [
        json!({"type":"agent_start"}),
        pi_message("error", Some("first turn failed")),
        json!({"type":"turn_start"}),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(outcome(execution::HarnessKind::Pi, &records), None);
}

#[test]
fn pi_a_new_agent_run_clears_terminal_evidence_without_a_new_message_end() {
    // A completed first run followed by a second `agent_start` and a settlement with no
    // assistant message: the earlier completion must not be inherited.
    let records = [
        json!({"type":"agent_start"}),
        pi_message("stop", None),
        json!({"type":"agent_start"}),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(outcome(execution::HarnessKind::Pi, &records), None);
}

#[test]
fn pi_a_final_tool_use_stop_reason_is_inconclusive() {
    // `toolUse` is an intermediate stop: the run may continue, so a settlement that follows
    // it does not prove an ordinary completion.
    let records = [
        json!({"type":"agent_start"}),
        pi_message("toolUse", None),
        json!({"type":"agent_settled","aborted":false}),
    ];
    assert_eq!(outcome(execution::HarnessKind::Pi, &records), None);
}
