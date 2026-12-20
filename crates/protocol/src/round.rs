//! Durable Round read models: one contiguous interval of actual work inside a Task.
//!
//! A Round is a durable child record of a Task, numbered Task-locally from 1 and never
//! scheduled separately. At most one Round is open per Task; two Rounds are always
//! separated by a Worker-observed Idle boundary. Progress is Round-local; the Task Result
//! stays Task-wide. These types are derived reads, never a second source of truth.

use serde::{Deserialize, Serialize};

use crate::activity::Usage;
use crate::id::TaskId;
use crate::progress::ProgressStep;

/// Default page size of `GET /v1/tasks/{id}/rounds`.
pub const DEFAULT_ROUNDS_LIMIT: usize = 20;
/// Maximum page size of `GET /v1/tasks/{id}/rounds`.
pub const MAX_ROUNDS_LIMIT: usize = 100;

/// Why an open Round ended. Every value is a Worker-observed boundary, never a verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RoundEndReason {
    /// All accepted work drained and the execution became idle.
    Idle,
    /// The execution closed (auto settlement or an accepted graceful Close drain).
    Closed,
    /// The execution conclusively terminated.
    Terminated,
    /// Explicit cancellation ended the execution.
    Cancelled,
    /// The whole-execution timeout ended the execution.
    Timeout,
    /// An explicit native Interrupt ended the active Round; the execution stays live and idle.
    Interrupted,
}

wire_tokens! {
    RoundEndReason {
        Idle => "idle",
        Closed => "closed",
        Terminated => "terminated",
        Cancelled => "cancelled",
        Timeout => "timeout",
        Interrupted => "interrupted",
    }
}

/// Derived Task-wide Round aggregates carried by Task records and Snapshot summaries.
///
/// Nothing here is stored as an independent Task-level value: the counts and totals are
/// derived from the durable Rounds (and their latest Progress snapshots). Unknown usage
/// stays `null`; an unsettled Round contributes observed work but no final result.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundStats {
    /// The one open Round, or `null` when the Task is between Rounds or not running.
    pub current: Option<u32>,
    /// Rounds the Hub has observed, settled or open.
    pub observed: u32,
    /// Rounds with an observed end and end reason.
    pub settled: u32,
    /// The latest Hub receipt time among settled Rounds; absent when none is settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_received_at_ms: Option<i64>,
    /// Completed (`done` or `skipped`) steps across every observed Round.
    pub completed_steps: u64,
    /// Known steps across every observed Round; unknown future work is not counted.
    pub known_steps: u64,
    /// Summed observed Round intervals in milliseconds; unknown is not zero.
    pub active_ms: u64,
    /// Normalized usage across attributable Rounds; `null` when none was reported.
    pub usage: Option<Usage>,
}

/// One durable Round without its Progress steps or Result text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundSummary {
    pub task_id: TaskId,
    /// Task-local Round number, starting at 1 and monotonic.
    pub number: u32,
    pub started_at_ms: i64,
    /// When the Round settled on the Worker clock; `null` while it is the open Round.
    pub ended_at_ms: Option<i64>,
    /// When the Hub accepted this Round's settlement; absent while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled_received_at_ms: Option<i64>,
    /// Why the Round ended; `null` while it is open.
    pub reason: Option<RoundEndReason>,
    /// The accepted idle input that began this Round; `null` for the initial launch.
    pub request_id: Option<String>,
    /// Normalized usage attributed to this Round; `null` when unreported.
    pub usage: Option<Usage>,
    /// Summed observed duration of completed tool calls in this Round, clamped to the
    /// Round duration. Absent when tool metrics were not observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_duration_ms: Option<u64>,
    /// Count of completed tool calls observed in this Round. Absent when not observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_count: Option<u64>,
    /// Count of completed tool calls observed as errors in this Round. Absent when not observed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_error_count: Option<u64>,
    pub completed_steps: u64,
    pub known_steps: u64,
    /// Whether this Round has a canonical final output/Result.
    pub has_result: bool,
}

/// One Round with its latest Round-local Progress and optional Result text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundDetail {
    #[serde(flatten)]
    pub summary: RoundSummary,
    /// Latest accepted Progress snapshot, in step-index order; `null` when unreported.
    pub progress: Option<Vec<ProgressStep>>,
    /// The Round's canonical final output as text; `null` when no complete output exists.
    pub result: Option<String>,
}

/// One ascending page of Round summaries.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundPage {
    pub rounds: Vec<RoundSummary>,
    /// Pass as `after` for the next page; `null` on the last page.
    pub next_after: Option<u32>,
}

/// `POST /v1/worker/tasks/{taskId}/rounds/{number}/result`.
///
/// Round Result text and Usage are Round-owned observations. They are not Activity items
/// and they are not fields of a lifecycle report. Either field may be absent. A newer
/// `observedAtMs` replaces an older observation of the same field; an absent field leaves
/// the stored value unchanged. Unknown Usage stays unknown.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoundResultReport {
    pub observed_at_ms: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
    /// Observed completed tool-call duration for this Round, in milliseconds. All three
    /// tool metrics are present together or all absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_duration_ms: Option<u64>,
    /// Completed tool-call count for this Round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call_count: Option<u64>,
    /// Completed tool-call error count for this Round.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_error_count: Option<u64>,
}

impl RoundResultReport {
    /// Validate the optional tool-metric triple: all three fields are present together, an
    /// error count cannot exceed the call count, and each value fits the persisted integer.
    pub fn tool_metrics(&self) -> Result<Option<(u64, u64, u64)>, &'static str> {
        const MAX_STORABLE: u64 = i64::MAX as u64;
        match (
            self.tool_duration_ms,
            self.tool_call_count,
            self.tool_error_count,
        ) {
            (None, None, None) => Ok(None),
            (Some(_), Some(calls), Some(errors)) if errors > calls => {
                Err("toolErrorCount must not exceed toolCallCount")
            }
            (Some(duration), Some(calls), Some(errors))
                if duration > MAX_STORABLE || calls > MAX_STORABLE || errors > MAX_STORABLE =>
            {
                Err("tool metrics exceed the storable integer range")
            }
            (Some(duration), Some(calls), Some(errors)) => Ok(Some((duration, calls, errors))),
            _ => Err("tool metrics require duration, call count, and error count together"),
        }
    }
}

/// Acknowledgement of one Round Result / Usage observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoundResultReceipt {
    pub task_id: TaskId,
    pub round_number: u32,
    /// `true` when this stamp was already stored and changed nothing.
    pub duplicate: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage() -> Usage {
        Usage {
            input_tokens: Some(1000),
            output_tokens: Some(500),
            cache_read_tokens: None,
            cache_write_tokens: None,
            reasoning_tokens: None,
        }
    }

    fn summary(number: u32, ended: Option<i64>) -> RoundSummary {
        RoundSummary {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            number,
            started_at_ms: 1_797_120_000_000,
            ended_at_ms: ended,
            settled_received_at_ms: ended.map(|value| value + 1),
            reason: ended.map(|_| RoundEndReason::Idle),
            request_id: None,
            usage: ended.map(|_| usage()),
            tool_duration_ms: ended.map(|_| 700),
            tool_call_count: ended.map(|_| 2),
            tool_error_count: ended.map(|_| 1),
            completed_steps: 1,
            known_steps: 3,
            has_result: ended.is_some(),
        }
    }

    #[test]
    fn round_stats_expose_derived_counts_without_a_percentage() {
        let stats = RoundStats {
            current: Some(2),
            observed: 2,
            settled: 1,
            settled_received_at_ms: Some(1_797_120_000_000),
            completed_steps: 4,
            known_steps: 7,
            active_ms: 900_000,
            usage: Some(usage()),
        };
        let value = serde_json::to_value(&stats).unwrap();
        assert_eq!(
            value,
            serde_json::json!({
                "current": 2,
                "observed": 2,
                "settled": 1,
                "settledReceivedAtMs": 1797120000000i64,
                "completedSteps": 4,
                "knownSteps": 7,
                "activeMs": 900000u64,
                "usage": {
                    "inputTokens": 1000,
                    "outputTokens": 500,
                    "cacheReadTokens": null,
                    "cacheWriteTokens": null,
                    "reasoningTokens": null
                }
            })
        );
        assert!(value.get("percentage").is_none());
        let round_trip: RoundStats = serde_json::from_value(value).unwrap();
        assert_eq!(round_trip, stats);
        assert_eq!(
            serde_json::to_value(RoundStats::default()).unwrap()["current"],
            serde_json::Value::Null
        );
    }

    #[test]
    fn round_summary_names_the_task_and_keeps_open_fields_null() {
        let open = summary(2, None);
        let value = serde_json::to_value(&open).unwrap();
        assert_eq!(value["taskId"], "ABCDEFGHJKMNPQRS");
        assert_eq!(value["number"], 2);
        assert_eq!(value["endedAtMs"], serde_json::Value::Null);
        assert_eq!(value["reason"], serde_json::Value::Null);
        assert_eq!(value["usage"], serde_json::Value::Null);
        assert!(value.get("toolDurationMs").is_none());
        assert_eq!(value["hasResult"], false);
        assert_eq!(serde_json::from_value::<RoundSummary>(value).unwrap(), open);
    }

    #[test]
    fn round_detail_flattens_its_summary_beside_progress_and_result() {
        let detail = RoundDetail {
            summary: summary(1, Some(1_797_120_300_000)),
            progress: Some(vec![ProgressStep {
                index: 1,
                title: "Build".into(),
                status: crate::StepStatus::Done,
                detail: None,
                estimate_min: 5,
                started_at_ms: None,
                ended_at_ms: None,
            }]),
            result: Some("# Round one\n".into()),
        };
        let value = serde_json::to_value(&detail).unwrap();
        assert_eq!(value["number"], 1);
        assert_eq!(value["reason"], "idle");
        assert_eq!(value["progress"][0]["title"], "Build");
        assert_eq!(value["result"], "# Round one\n");
        assert!(value.get("summary").is_none(), "the summary is flattened");
        assert_eq!(
            serde_json::from_value::<RoundDetail>(value).unwrap(),
            detail
        );

        let absent = RoundDetail {
            summary: summary(2, None),
            progress: None,
            result: None,
        };
        let value = serde_json::to_value(&absent).unwrap();
        assert_eq!(value["progress"], serde_json::Value::Null);
        assert_eq!(value["result"], serde_json::Value::Null);
    }

    #[test]
    fn round_page_is_ascending_with_a_null_final_cursor() {
        let page = RoundPage {
            rounds: vec![summary(1, Some(1_797_120_300_000)), summary(2, None)],
            next_after: Some(2),
        };
        let value = serde_json::to_value(&page).unwrap();
        assert_eq!(value["rounds"][0]["number"], 1);
        assert_eq!(value["nextAfter"], 2);
        assert_eq!(serde_json::from_value::<RoundPage>(value).unwrap(), page);
        assert_eq!(
            serde_json::to_value(RoundPage::default()).unwrap(),
            serde_json::json!({ "rounds": [], "nextAfter": null })
        );
    }

    #[test]
    fn round_tool_metrics_are_optional_complete_and_bounded_by_the_report() {
        let report = RoundResultReport {
            observed_at_ms: 10,
            text: None,
            usage: None,
            tool_duration_ms: Some(120),
            tool_call_count: Some(3),
            tool_error_count: Some(1),
        };
        assert_eq!(report.tool_metrics(), Ok(Some((120, 3, 1))));

        let absent = RoundResultReport {
            observed_at_ms: 10,
            text: None,
            usage: None,
            tool_duration_ms: None,
            tool_call_count: None,
            tool_error_count: None,
        };
        assert_eq!(absent.tool_metrics(), Ok(None));

        let max_storable = i64::MAX as u64;
        let boundary = RoundResultReport {
            observed_at_ms: 10,
            text: None,
            usage: None,
            tool_duration_ms: Some(max_storable),
            tool_call_count: Some(max_storable),
            tool_error_count: Some(0),
        };
        assert_eq!(
            boundary.tool_metrics(),
            Ok(Some((max_storable, max_storable, 0)))
        );

        for (duration, calls, errors) in [
            (Some(1), Some(1), None),
            (Some(1), None, Some(0)),
            (None, Some(1), Some(0)),
            (Some(1), Some(1), Some(2)),
            (Some(max_storable + 1), Some(0), Some(0)),
            (Some(0), Some(max_storable + 1), Some(0)),
            (Some(0), Some(u64::MAX), Some(u64::MAX)),
        ] {
            let invalid = RoundResultReport {
                observed_at_ms: 10,
                text: None,
                usage: None,
                tool_duration_ms: duration,
                tool_call_count: calls,
                tool_error_count: errors,
            };
            assert!(
                invalid.tool_metrics().is_err(),
                "{duration:?}/{calls:?}/{errors:?}"
            );
        }
    }

    #[test]
    fn end_reasons_use_the_documented_tokens() {
        for reason in [
            RoundEndReason::Idle,
            RoundEndReason::Closed,
            RoundEndReason::Terminated,
            RoundEndReason::Cancelled,
            RoundEndReason::Timeout,
        ] {
            assert_eq!(RoundEndReason::parse(reason.as_str()), Some(reason));
        }
        assert_eq!(RoundEndReason::parse("failed"), None);
        assert_eq!(RoundEndReason::Idle.as_str(), "idle");
    }
}
