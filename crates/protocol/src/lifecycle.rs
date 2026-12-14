//! Ordered Worker lifecycle reporting: the serialized boundary between execution and the
//! Hub Task lifecycle (`worker-protocol.md#lifecycle-reporting`).
//!
//! The Worker's driver publishes one [`LifecycleReport`] per observed transition, in order,
//! with a per-claim sequence starting at 1. The Hub rejects a stale, gap, or conflicting
//! report, so the stored Task state can never be skipped or replayed out of order. A
//! heartbeat never produces a business transition, and an accepted `append` never predicts
//! a start: the transition is published only after the serialized driver observes it.

use crate::activity::{
    ActivityData, ActivityItem, ActivityStatus, MessageRole, Usage, MAX_OUTPUT_TEXT_BYTES,
};
use crate::id::TaskId;
use crate::progress::ProgressReportRequest;
use crate::result::sha256_hex;
use crate::round::RoundEndReason;
use serde::{Deserialize, Serialize};

/// One observed lifecycle transition with its per-claim monotonic sequence.
///
/// `seq` starts at 1 and increases by exactly one per accepted report; `observedAtMs` is
/// the Worker-clock instant the serialized driver observed the transition. The pair is the
/// report's identity: repeating the same sequence with the same digest is an exact retry
/// and is acknowledged as a duplicate, never applied twice.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleReport {
    pub seq: u64,
    pub observed_at_ms: i64,
    pub event: LifecycleEvent,
}

/// One tagged lifecycle transition. `kind` is camelCase on the wire.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum LifecycleEvent {
    /// Accepted idle input will be handed to the live native control channel; no Round has
    /// started yet.
    Starting { request_id: String },
    /// Actual execution evidence: open the next Round and enter `running`.
    Begin {
        round_number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// Accepted idle input was conclusively rejected without starting any work; no Round is
    /// created and the Task returns to `idle`.
    Rejected {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// A graceful Close latched: the Task drains previously accepted work and cannot accept
    /// new input.
    Closing,
    /// Explicitly settle the open Round before any Finish. `output` carries the canonical
    /// final output Activity of that Round; `progress` its latest Round-local snapshot.
    Settle {
        round_number: u32,
        reason: RoundEndReason,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        output: Option<Box<ActivityItem>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<Usage>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        progress: Option<ProgressReportRequest>,
    },
    /// Handling ended: the Worker proved the execution gone or that no launch happened.
    Finish,
}

impl LifecycleReport {
    /// Validate the report shape without consulting Hub state.
    ///
    /// Control request IDs must be usable for idle-start correlation, the `Settle` output
    /// must belong to the settled Round, and that output may only be a canonical `output`
    /// item or a complete assistant message. Progress must name the same Round.
    pub fn validate(&self) -> Result<(), LifecycleValidationError> {
        if self.seq == 0 {
            return Err(LifecycleValidationError::ZeroSeq);
        }
        match &self.event {
            LifecycleEvent::Starting { request_id } => {
                validate_request_id(request_id)?;
            }
            LifecycleEvent::Begin {
                round_number,
                request_id,
            } => {
                if *round_number == 0 {
                    return Err(LifecycleValidationError::ZeroRound);
                }
                if let Some(request_id) = request_id {
                    validate_request_id(request_id)?;
                }
            }
            LifecycleEvent::Rejected { request_id } => {
                if let Some(request_id) = request_id {
                    validate_request_id(request_id)?;
                }
            }
            LifecycleEvent::Settle {
                round_number,
                output,
                progress,
                ..
            } => {
                if *round_number == 0 {
                    return Err(LifecycleValidationError::ZeroRound);
                }
                if let Some(output) = output {
                    validate_output(output, *round_number)?;
                }
                if let Some(progress) = progress {
                    if progress.round_number != *round_number {
                        return Err(LifecycleValidationError::ProgressRoundMismatch {
                            settle: *round_number,
                            progress: progress.round_number,
                        });
                    }
                    progress
                        .validate()
                        .map_err(|_| LifecycleValidationError::InvalidProgress)?;
                }
            }
            LifecycleEvent::Closing | LifecycleEvent::Finish => {}
        }
        Ok(())
    }

    /// Lowercase hex SHA-256 of the canonical serialized report.
    ///
    /// Repeating an accepted sequence with the same digest is an exact retry; the Hub
    /// acknowledges it as a duplicate instead of applying it again.
    pub fn digest(&self) -> String {
        sha256_hex(&serde_json::to_vec(self).expect("a LifecycleReport always serializes"))
    }
}

/// Acknowledgement of one accepted lifecycle report.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LifecycleReceipt {
    pub task_id: TaskId,
    /// The accepted sequence; equal to the report's sequence.
    pub seq: u64,
    /// `true` when this sequence and digest were already accepted exactly.
    pub duplicate: bool,
}

/// Rejection reasons for a malformed [`LifecycleReport`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LifecycleValidationError {
    #[error("lifecycle sequence starts at 1")]
    ZeroSeq,
    #[error("a Round number is a positive integer")]
    ZeroRound,
    #[error("the embedded requestId is not a valid control request ID")]
    InvalidRequestId,
    #[error("settle Round {settle} carries progress for Round {progress}")]
    ProgressRoundMismatch { settle: u32, progress: u32 },
    #[error("the embedded Progress report is invalid")]
    InvalidProgress,
    #[error("the settle output belongs to Round {output}, not Round {settle}")]
    OutputRoundMismatch { settle: u32, output: u32 },
    #[error(
        "the settle output must be the Round's canonical output or a complete assistant message"
    )]
    InvalidOutput,
}

/// A control request ID must be one this contract can correlate an idle start with.
fn validate_request_id(request_id: &str) -> Result<(), LifecycleValidationError> {
    if crate::control::valid_control_request_id(request_id) {
        Ok(())
    } else {
        Err(LifecycleValidationError::InvalidRequestId)
    }
}

/// The settle output may only reference this Round, and only as canonical final output: an
/// `output` item or a complete assistant message. Its text obeys the existing Activity bound.
fn validate_output(output: &ActivityItem, round: u32) -> Result<(), LifecycleValidationError> {
    let round_number = output
        .round_number
        .ok_or(LifecycleValidationError::InvalidOutput)?;
    if round_number != round {
        return Err(LifecycleValidationError::OutputRoundMismatch {
            settle: round,
            output: round_number,
        });
    }
    match &output.data {
        ActivityData::Output(data) => {
            if data.text.trim().is_empty() || data.text.len() > MAX_OUTPUT_TEXT_BYTES {
                return Err(LifecycleValidationError::InvalidOutput);
            }
        }
        ActivityData::Message(data) => {
            if data.role != MessageRole::Assistant
                || data.status != ActivityStatus::Completed
                || data.text.trim().is_empty()
                || data.text.len() > MAX_OUTPUT_TEXT_BYTES
            {
                return Err(LifecycleValidationError::InvalidOutput);
            }
        }
        _ => return Err(LifecycleValidationError::InvalidOutput),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::{ActivityData, ActivityItem};
    use crate::progress::{ProgressFileDocument, ProgressStep, StepStatus};

    fn item(seq: u64, text: &str) -> ActivityItem {
        ActivityItem::new(
            seq,
            ActivityData::Output(crate::OutputData { text: text.into() }),
        )
    }

    fn progress(round_number: u32) -> ProgressReportRequest {
        ProgressReportRequest {
            observed_at_ms: 1_797_120_000_000,
            round_number,
            report: ProgressFileDocument {
                progress: vec![ProgressStep {
                    index: 1,
                    title: "Work".into(),
                    status: StepStatus::Done,
                    detail: None,
                    estimate_min: 1,
                    started_at_ms: None,
                    ended_at_ms: None,
                }],
            },
        }
    }

    #[test]
    fn events_are_internally_tagged_camel_case() {
        let starting = LifecycleEvent::Starting {
            request_id: "req_1".into(),
        };
        assert_eq!(
            serde_json::to_value(&starting).unwrap(),
            serde_json::json!({ "kind": "starting", "requestId": "req_1" })
        );
        let begin = LifecycleEvent::Begin {
            round_number: 2,
            request_id: None,
        };
        assert_eq!(
            serde_json::to_value(&begin).unwrap(),
            serde_json::json!({ "kind": "begin", "roundNumber": 2 }),
            "an absent request ID is omitted"
        );
        assert_eq!(
            serde_json::to_value(LifecycleEvent::Rejected { request_id: None }).unwrap(),
            serde_json::json!({ "kind": "rejected" })
        );
        assert_eq!(
            serde_json::to_value(LifecycleEvent::Closing).unwrap(),
            serde_json::json!({ "kind": "closing" })
        );
        assert_eq!(
            serde_json::to_value(LifecycleEvent::Finish).unwrap(),
            serde_json::json!({ "kind": "finish" })
        );
        let settle = LifecycleEvent::Settle {
            round_number: 1,
            reason: RoundEndReason::Idle,
            output: Some(Box::new(item(7, "done"))),
            usage: None,
            progress: Some(progress(1)),
        };
        let value = serde_json::to_value(&settle).unwrap();
        assert_eq!(value["kind"], "settle");
        assert_eq!(value["reason"], "idle");
        assert_eq!(value["output"]["kind"], "output");
        assert_eq!(value["output"]["data"]["text"], "done");
        assert_eq!(value["progress"]["roundNumber"], 1);
        assert!(value.get("usage").is_none());
        assert_eq!(
            serde_json::from_value::<LifecycleEvent>(value).unwrap(),
            settle
        );
        assert!(serde_json::from_str::<LifecycleEvent>(r#"{"kind":"paused"}"#).is_err());
    }

    #[test]
    fn a_report_round_trips_and_has_a_stable_digest() {
        let report = LifecycleReport {
            seq: 1,
            observed_at_ms: 1_797_120_000_000,
            event: LifecycleEvent::Settle {
                round_number: 1,
                reason: RoundEndReason::Closed,
                output: None,
                usage: Some(Usage {
                    input_tokens: Some(10),
                    output_tokens: Some(2),
                    cache_read_tokens: None,
                    cache_write_tokens: None,
                    reasoning_tokens: None,
                }),
                progress: None,
            },
        };
        assert_eq!(report.validate(), Ok(()));
        let value = serde_json::to_value(&report).unwrap();
        assert_eq!(value["seq"], 1);
        assert_eq!(value["observedAtMs"], 1_797_120_000_000i64);
        assert_eq!(
            serde_json::from_value::<LifecycleReport>(value).unwrap(),
            report
        );
        assert_eq!(report.digest(), report.digest());
        assert_eq!(report.digest().len(), 64);
        let mut replayed = report.clone();
        replayed.seq = 2;
        assert_ne!(report.digest(), replayed.digest());
    }

    #[test]
    fn validation_names_zero_sequences_and_rounds() {
        let zero_seq = LifecycleReport {
            seq: 0,
            observed_at_ms: 1,
            event: LifecycleEvent::Finish,
        };
        assert_eq!(zero_seq.validate(), Err(LifecycleValidationError::ZeroSeq));
        let zero_round = LifecycleReport {
            seq: 1,
            observed_at_ms: 1,
            event: LifecycleEvent::Begin {
                round_number: 0,
                request_id: None,
            },
        };
        assert_eq!(
            zero_round.validate(),
            Err(LifecycleValidationError::ZeroRound)
        );
    }

    #[test]
    fn settle_progress_must_name_the_same_round() {
        let mismatched = LifecycleReport {
            seq: 3,
            observed_at_ms: 1,
            event: LifecycleEvent::Settle {
                round_number: 2,
                reason: RoundEndReason::Idle,
                output: None,
                usage: None,
                progress: Some(progress(1)),
            },
        };
        assert_eq!(
            mismatched.validate(),
            Err(LifecycleValidationError::ProgressRoundMismatch {
                settle: 2,
                progress: 1
            })
        );
        let mut matching = mismatched;
        if let LifecycleEvent::Settle {
            progress: embedded_progress,
            ..
        } = &mut matching.event
        {
            *embedded_progress = Some(progress(2));
        }
        assert_eq!(matching.validate(), Ok(()));
    }

    #[test]
    fn control_request_ids_are_validated_where_they_correlate_a_start() {
        let invalid = LifecycleReport {
            seq: 1,
            observed_at_ms: 1,
            event: LifecycleEvent::Starting {
                request_id: "has space".into(),
            },
        };
        assert_eq!(
            invalid.validate(),
            Err(LifecycleValidationError::InvalidRequestId)
        );
        let invalid_begin = LifecycleReport {
            seq: 2,
            observed_at_ms: 2,
            event: LifecycleEvent::Begin {
                round_number: 1,
                request_id: Some(String::new()),
            },
        };
        assert_eq!(
            invalid_begin.validate(),
            Err(LifecycleValidationError::InvalidRequestId)
        );
        let invalid_rejected = LifecycleReport {
            seq: 3,
            observed_at_ms: 3,
            event: LifecycleEvent::Rejected {
                request_id: Some("x".repeat(65)),
            },
        };
        assert_eq!(
            invalid_rejected.validate(),
            Err(LifecycleValidationError::InvalidRequestId)
        );
        // An omitted request ID stays valid: only accepted idle input carries one.
        assert_eq!(
            LifecycleReport {
                seq: 4,
                observed_at_ms: 4,
                event: LifecycleEvent::Rejected { request_id: None },
            }
            .validate(),
            Ok(())
        );
    }

    #[test]
    fn settle_output_must_be_canonical_and_belong_to_the_round() {
        let settle = |output: ActivityItem| LifecycleReport {
            seq: 5,
            observed_at_ms: 5,
            event: LifecycleEvent::Settle {
                round_number: 2,
                reason: RoundEndReason::Idle,
                output: Some(Box::new(output)),
                usage: None,
                progress: None,
            },
        };

        assert_eq!(
            settle(item(7, "unattributed")).validate(),
            Err(LifecycleValidationError::InvalidOutput)
        );
        let mut wrong_round = item(7, "done");
        wrong_round.round_number = Some(1);
        assert_eq!(
            settle(wrong_round).validate(),
            Err(LifecycleValidationError::OutputRoundMismatch {
                settle: 2,
                output: 1
            })
        );

        // An assistant message is acceptable only when complete; a running or user message is
        // not final output.
        let message = |role, status| {
            ActivityItem::new(
                8,
                ActivityData::Message(crate::activity::MessageData {
                    role,
                    status,
                    text: "answer".into(),
                    is_synthetic: None,
                }),
            )
        };
        let mut complete = message(MessageRole::Assistant, ActivityStatus::Completed);
        complete.round_number = Some(2);
        assert_eq!(settle(complete).validate(), Ok(()));
        let mut running = message(MessageRole::Assistant, ActivityStatus::Running);
        running.round_number = Some(2);
        assert_eq!(
            settle(running).validate(),
            Err(LifecycleValidationError::InvalidOutput)
        );
        let mut user = message(MessageRole::User, ActivityStatus::Completed);
        user.round_number = Some(2);
        assert_eq!(
            settle(user).validate(),
            Err(LifecycleValidationError::InvalidOutput)
        );
        // Tool calls and errors are never the canonical final output.
        let mut error = ActivityItem::new(
            9,
            ActivityData::Error(crate::activity::ErrorData {
                text: "boom".into(),
                code: None,
            }),
        );
        error.round_number = Some(2);
        assert_eq!(
            settle(error).validate(),
            Err(LifecycleValidationError::InvalidOutput)
        );
    }

    #[test]
    fn receipt_names_the_task_and_sequence() {
        let receipt = LifecycleReceipt {
            task_id: TaskId::new("ABCDEFGHJKMNPQRS"),
            seq: 4,
            duplicate: true,
        };
        assert_eq!(
            serde_json::to_value(&receipt).unwrap(),
            serde_json::json!({
                "taskId": "ABCDEFGHJKMNPQRS",
                "seq": 4,
                "duplicate": true
            })
        );
    }
}
