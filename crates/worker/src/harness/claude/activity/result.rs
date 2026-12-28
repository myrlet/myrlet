//! Claude `result` records: turn-end boundaries and the run's final native outcome.

use serde_json::{Map, Value};

use protocol as p;

use crate::activity::{
    bool_field, error_event, first_string, lifecycle_event, string_field, ActivityEvent,
    RunEndOutcome,
};

use super::{with_parent, ClaudeParser};

impl ClaudeParser {
    pub(super) fn push_result(
        &mut self,
        obj: &Map<String, Value>,
        facts: &mut crate::activity::RunFacts,
        timestamp: Option<i64>,
        out: &mut Vec<ActivityEvent>,
    ) {
        if is_empty_task_notification_result(obj) {
            return;
        }
        // The result of the initial `init` is the authoritative session id; an interrupted
        // turn's result must not move the run onto a different session.
        if facts.session_id.is_none() {
            if let Some(session) = string_field(obj, "session_id") {
                facts.session_id = Some(session.to_owned());
            }
        }
        let text = string_field(obj, "result").map(str::to_owned);
        let is_error = bool_field(obj, "is_error") == Some(true);
        let terminal_reason = string_field(obj, "terminal_reason").map(str::to_owned);
        let raw_stop_reason = first_string(obj, &["stop_reason", "terminal_reason", "subtype"]);
        // This turn is now the last one that ran, so its terminal state is the run outcome.
        // `terminal_reason` is authoritative; `subtype` is not (a provider failure still
        // reports `subtype: "success"` on 2.1.3xx). An unrecognized reason is logged: an
        // error flag still makes it a conclusive failure, otherwise it stays unknown.
        let outcome = classify_result(is_error, terminal_reason.as_deref());
        // The Turn End uses the same authoritative classification, so an explicitly failed
        // turn cannot look like a plain successful step even when `subtype`/`stop_reason`
        // says success. A completed turn still preserves a native non-success stop reason
        // (for example `max_tokens`), and an unknown outcome stays visible as `unknown`.
        let stop_reason = Some(match outcome {
            Some(RunEndOutcome::Completed) => raw_stop_reason
                .clone()
                .filter(|reason| !p::is_plain_step_stop_reason(reason))
                .unwrap_or_else(|| "completed".to_owned()),
            Some(RunEndOutcome::Failed) => "failed".to_owned(),
            Some(RunEndOutcome::Interrupted) => "interrupted".to_owned(),
            None => "unknown".to_owned(),
        });
        // A `result` closes one native turn; the Session stays open for later follow-ups and
        // Resume, and its boundary is not reported per turn.
        if self.turn_open {
            self.turn_open = false;
            let mut boundary = with_parent(
                lifecycle_event(p::LifecycleScope::Turn, p::LifecyclePhase::End),
                None,
                "result",
                stop_reason.as_deref(),
                None,
                timestamp,
            );
            if let p::ActivityData::Lifecycle(data) = &mut boundary.data {
                data.stop_reason = stop_reason.clone();
                data.will_retry = bool_field(obj, "will_retry");
                data.aborted = bool_field(obj, "aborted");
            }
            out.push(boundary);
        }
        facts.end_outcome = outcome;
        if is_error {
            let detail = text
                .filter(|text| !text.is_empty())
                .or_else(|| raw_stop_reason.clone())
                .unwrap_or_else(|| "the Harness reported an error".to_owned());
            let mut event = error_event(detail);
            event.timestamp_ms = timestamp;
            out.push(event);
        }
    }
}

/// A batched background-task notification emits one empty `result` before the real
/// foreground result. It is not a native turn end for either settlement or Activity.
pub(crate) fn is_empty_task_notification_result(obj: &Map<String, Value>) -> bool {
    obj.get("origin")
        .and_then(Value::as_object)
        .and_then(|origin| string_field(origin, "kind"))
        == Some("task-notification")
        && obj.get("num_turns").and_then(Value::as_u64) == Some(0)
}

/// The final-turn outcome from one `result` record.
///
/// `terminal_reason` distinguishes ordinary completion from a provider failure or an abort.
/// `is_error` is authoritative when the two disagree (a provider failure in 2.1.3xx still
/// reports `subtype: "success"`, and an error flag on a `completed` reason is contradictory).
/// A missing reason falls back to `is_error` for older CLIs that omit it; a reason this
/// adapter does not know is logged, becomes `failed` only when the native error flag is set,
/// and is otherwise left unknown rather than guessed.
fn classify_result(is_error: bool, terminal_reason: Option<&str>) -> Option<RunEndOutcome> {
    match terminal_reason {
        Some(reason) if reason.starts_with("aborted") => Some(RunEndOutcome::Interrupted),
        Some("api_error") => Some(RunEndOutcome::Failed),
        Some("completed") if is_error => Some(RunEndOutcome::Failed),
        Some("completed") => Some(RunEndOutcome::Completed),
        Some(reason) => {
            tracing::warn!(reason, "unrecognized Claude result terminal_reason");
            is_error.then_some(RunEndOutcome::Failed)
        }
        None if is_error => Some(RunEndOutcome::Failed),
        None => Some(RunEndOutcome::Completed),
    }
}
