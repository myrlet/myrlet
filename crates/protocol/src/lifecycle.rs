//! Ordered Worker lifecycle reporting: the serialized boundary between execution and the
//! Hub Task lifecycle (`worker-protocol.md#lifecycle-reporting`).
//!
//! The Worker's driver publishes one [`LifecycleReport`] per observed transition, in order,
//! with a per-claim sequence starting at 1. The Hub rejects a stale, gap, or conflicting
//! report, so the stored Task state can never be skipped or replayed out of order. A
//! heartbeat never produces a business transition, and an accepted `append` never predicts
//! a start: the transition is published only after the serialized driver observes it.

use crate::id::TaskId;
use crate::result::sha256_hex;
use crate::round::RoundEndReason;
use serde::{Deserialize, Serialize};

/// Upper bound on a Worker-captured abnormal-termination diagnostic (stderr head), in UTF-8 bytes.
pub const MAX_FAILURE_DIAGNOSTIC_BYTES: usize = 2 * 1024;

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
    /// Actual execution evidence: open the next Round and enter `running`.
    ///
    /// Round 1 begins from `starting`, or from a zero-Round `idle` Task through accepted
    /// idle input carrying its `request_id`. A later Round begins directly from `idle`.
    /// An accepted Append is a control outcome and is not a lifecycle event.
    Begin {
        round_number: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// A startup prompt, or an accepted idle input, was conclusively rejected without
    /// starting any work. No Round is created.
    Rejected {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
    },
    /// A graceful Close latched: the Task drains previously accepted work and cannot accept
    /// new input.
    Closing,
    /// Abnormal termination with no open Round, including a spawn failure or a launch that
    /// exited before Round 1 opened. `diagnostic` carries the bounded readable failure
    /// observation (for example the Harness stderr head). It moves the claimed Task to the
    /// terminal `failed` state and opens no Round.
    Terminated { diagnostic: String },
    /// Explicitly settle the open Round before any Finish. Output, Usage and Progress are
    /// not lifecycle data; each is reported on its own path.
    Settle {
        round_number: u32,
        reason: RoundEndReason,
    },
    /// Handling ended: the Worker proved the execution gone or that no launch happened.
    Finish,
}

impl LifecycleReport {
    /// Validate the report shape without consulting Hub state.
    ///
    /// Control request IDs must be usable for correlation. A Round number is positive.
    /// Settlement carries no observational payload.
    pub fn validate(&self) -> Result<(), LifecycleValidationError> {
        if self.seq == 0 {
            return Err(LifecycleValidationError::ZeroSeq);
        }
        match &self.event {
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
            LifecycleEvent::Settle { round_number, .. } => {
                if *round_number == 0 {
                    return Err(LifecycleValidationError::ZeroRound);
                }
            }
            LifecycleEvent::Rejected { request_id } => {
                if let Some(request_id) = request_id {
                    validate_request_id(request_id)?;
                }
            }
            LifecycleEvent::Terminated { diagnostic } => {
                if diagnostic.len() > MAX_FAILURE_DIAGNOSTIC_BYTES {
                    return Err(LifecycleValidationError::DiagnosticTooLong);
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

/// The pull-Worker settlement outcome requested by CLI or MCP.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettleOutcomeKind {
    Idle,
    Finished,
    Failed,
}

impl SettleOutcomeKind {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "idle" => Some(Self::Idle),
            "finished" => Some(Self::Finished),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// The canonical ordered lifecycle event plan for one settlement outcome.
///
/// The Hub Remote MCP settle tool and the CLI pull lifecycle both derive their events from
/// this one function, including the replay-safe `failed` case where the terminating
/// transition committed before its ACK was lost.
pub fn settle_lifecycle_events(
    outcome: SettleOutcomeKind,
    open_round: Option<u32>,
    task_status: Option<crate::TaskStatus>,
    diagnostic: Option<String>,
) -> Result<Vec<LifecycleEvent>, &'static str> {
    let mut events = Vec::new();
    match outcome {
        SettleOutcomeKind::Idle => {
            let round = open_round.ok_or("no open Round to settle")?;
            events.push(LifecycleEvent::Settle {
                round_number: round,
                reason: RoundEndReason::Idle,
            });
        }
        SettleOutcomeKind::Finished => {
            if let Some(round) = open_round {
                events.push(LifecycleEvent::Settle {
                    round_number: round,
                    reason: RoundEndReason::Idle,
                });
            }
            events.push(LifecycleEvent::Finish);
        }
        SettleOutcomeKind::Failed => {
            if open_round.is_none() && task_status == Some(crate::TaskStatus::Failed) {
                events.push(LifecycleEvent::Finish);
            } else if let Some(round) = open_round {
                events.push(LifecycleEvent::Settle {
                    round_number: round,
                    reason: RoundEndReason::Terminated,
                });
                events.push(LifecycleEvent::Finish);
            } else {
                events.push(LifecycleEvent::Terminated {
                    diagnostic: diagnostic
                        .unwrap_or_else(|| "pull Worker reported failure".to_owned()),
                });
                events.push(LifecycleEvent::Finish);
            }
        }
    }
    Ok(events)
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
    #[error("the termination diagnostic exceeds the {MAX_FAILURE_DIAGNOSTIC_BYTES} byte bound")]
    DiagnosticTooLong,
}

/// A control request ID must be one this contract can correlate an idle start with.
fn validate_request_id(request_id: &str) -> Result<(), LifecycleValidationError> {
    if crate::control::valid_control_request_id(request_id) {
        Ok(())
    } else {
        Err(LifecycleValidationError::InvalidRequestId)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(event: LifecycleEvent) -> LifecycleReport {
        LifecycleReport {
            seq: 1,
            observed_at_ms: 1,
            event,
        }
    }

    #[test]
    fn events_are_internally_tagged_camel_case() {
        let begin = LifecycleEvent::Begin {
            round_number: 2,
            request_id: None,
        };
        assert_eq!(
            serde_json::to_value(&begin).unwrap(),
            serde_json::json!({ "kind": "begin", "roundNumber": 2 })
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
            serde_json::to_value(LifecycleEvent::Terminated {
                diagnostic: "missing node".into(),
            })
            .unwrap(),
            serde_json::json!({ "kind": "terminated", "diagnostic": "missing node" })
        );
        assert_eq!(
            serde_json::to_value(LifecycleEvent::Finish).unwrap(),
            serde_json::json!({ "kind": "finish" })
        );
        assert_eq!(
            serde_json::to_value(LifecycleEvent::Settle {
                round_number: 1,
                reason: RoundEndReason::Idle,
            })
            .unwrap(),
            serde_json::json!({ "kind": "settle", "roundNumber": 1, "reason": "idle" })
        );
    }

    #[test]
    fn a_zero_sequence_or_round_is_rejected() {
        let mut report = sample(LifecycleEvent::Finish);
        report.seq = 0;
        assert!(matches!(
            report.validate(),
            Err(LifecycleValidationError::ZeroSeq)
        ));
        assert!(matches!(
            sample(LifecycleEvent::Begin {
                round_number: 0,
                request_id: None,
            })
            .validate(),
            Err(LifecycleValidationError::ZeroRound)
        ));
        assert!(matches!(
            sample(LifecycleEvent::Settle {
                round_number: 0,
                reason: RoundEndReason::Closed,
            })
            .validate(),
            Err(LifecycleValidationError::ZeroRound)
        ));
    }

    #[test]
    fn a_begin_request_id_must_be_a_control_id() {
        assert!(sample(LifecycleEvent::Begin {
            round_number: 2,
            request_id: Some("ok_1".into()),
        })
        .validate()
        .is_ok());
        assert!(matches!(
            sample(LifecycleEvent::Begin {
                round_number: 2,
                request_id: Some("bad id".into()),
            })
            .validate(),
            Err(LifecycleValidationError::InvalidRequestId)
        ));
    }

    #[test]
    fn a_termination_diagnostic_is_bounded_to_two_kib() {
        assert!(sample(LifecycleEvent::Terminated {
            diagnostic: "é".repeat(MAX_FAILURE_DIAGNOSTIC_BYTES / 2),
        })
        .validate()
        .is_ok());
        assert!(matches!(
            sample(LifecycleEvent::Terminated {
                diagnostic: "x".repeat(MAX_FAILURE_DIAGNOSTIC_BYTES + 1),
            })
            .validate(),
            Err(LifecycleValidationError::DiagnosticTooLong)
        ));
    }

    #[test]
    fn settlement_events_have_one_shared_plan() {
        assert_eq!(
            settle_lifecycle_events(SettleOutcomeKind::Idle, Some(2), None, None).unwrap(),
            vec![LifecycleEvent::Settle {
                round_number: 2,
                reason: RoundEndReason::Idle,
            }]
        );
        assert_eq!(
            settle_lifecycle_events(SettleOutcomeKind::Finished, Some(1), None, None).unwrap(),
            vec![
                LifecycleEvent::Settle {
                    round_number: 1,
                    reason: RoundEndReason::Idle,
                },
                LifecycleEvent::Finish,
            ]
        );
        assert_eq!(
            settle_lifecycle_events(
                SettleOutcomeKind::Failed,
                None,
                Some(crate::TaskStatus::Failed),
                Some("ignored on replay".into()),
            )
            .unwrap(),
            vec![LifecycleEvent::Finish]
        );
        assert_eq!(
            settle_lifecycle_events(
                SettleOutcomeKind::Failed,
                None,
                Some(crate::TaskStatus::Starting),
                None,
            )
            .unwrap(),
            vec![
                LifecycleEvent::Terminated {
                    diagnostic: "pull Worker reported failure".into(),
                },
                LifecycleEvent::Finish,
            ]
        );
    }

    #[test]
    fn the_digest_is_stable_for_the_same_report() {
        let report = sample(LifecycleEvent::Finish);
        assert_eq!(report.digest(), report.digest());
        assert_eq!(report.digest().len(), 64);
    }
}
