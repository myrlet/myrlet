//! The bounded window of recent control request IDs for one native execution
//! (`worker-protocol.md#live-harness-control`, Correlation and staleness).

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlPayload,
};

/// Request IDs remembered per execution.
pub const RECENT_REQUESTS: usize = 128;

/// What identifies "the same request" behind one request ID.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Fingerprint {
    pub operation: ControlOperation,
    /// Keep the checkpoint bounded without retaining native input.
    pub message_hash: String,
    /// The compare-and-act Round guard, part of the request identity so a repeated ID with a
    /// different guard is a different request.
    pub after_round: Option<u32>,
}

impl From<&TaskControlPayload> for Fingerprint {
    fn from(request: &TaskControlPayload) -> Self {
        Self {
            operation: request.operation,
            message_hash: protocol::sha256_hex(
                request.message.as_deref().unwrap_or_default().as_bytes(),
            ),
            after_round: request.after_round,
        }
    }
}

/// The result of registering a mutating request ID before any native write.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Registered {
    /// A new ID: apply the request.
    Fresh,
    /// The same request was answered before: return its recorded answer.
    Answered(ControlAnswer),
    /// The same request is still being processed.
    InFlight,
    /// The ID was used for a different request.
    Reused,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "ControlAnswer", rename_all = "camelCase")]
struct Answer {
    outcome: ControlOutcome,
    reason: Option<ControlReason>,
    round_number: Option<u32>,
    starts_round: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
enum Status {
    Pending,
    Answered(#[serde(with = "Answer")] ControlAnswer),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    request_id: String,
    fingerprint: Fingerprint,
    status: Status,
}

/// A single FIFO preserves eviction order across serialization.
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent(VecDeque<Entry>);

impl Recent {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Only a fresh reservation may reach native dispatch. An interrupted write
    /// has no durable answer, so its ID stays uncertain until FIFO eviction.
    pub fn reserve(
        &mut self,
        request: &TaskControlPayload,
        open_round: Option<u32>,
    ) -> Option<ControlAnswer> {
        let (outcome, reason) = match self.register(&request.request_id, request.into()) {
            Registered::Fresh => return None,
            Registered::Answered(answer) => return Some(answer),
            Registered::InFlight => (ControlOutcome::Uncertain, ControlReason::RequestInFlight),
            Registered::Reused => (ControlOutcome::Rejected, ControlReason::RequestIdReused),
        };
        let mut answer = ControlAnswer::bare(outcome, reason);
        answer.round_number = open_round;
        Some(answer)
    }

    fn register(&mut self, request_id: &str, fingerprint: Fingerprint) -> Registered {
        if let Some(entry) = self.0.iter().find(|entry| entry.request_id == request_id) {
            return if entry.fingerprint != fingerprint {
                Registered::Reused
            } else {
                match &entry.status {
                    Status::Pending => Registered::InFlight,
                    Status::Answered(answer) => Registered::Answered(answer.clone()),
                }
            };
        }
        if self.0.len() >= RECENT_REQUESTS {
            self.0.pop_front();
        }
        self.0.push_back(Entry {
            request_id: request_id.to_owned(),
            fingerprint,
            status: Status::Pending,
        });
        Registered::Fresh
    }

    /// Record the final answer of a registered request.
    pub fn record(&mut self, request_id: &str, answer: ControlAnswer) {
        if let Some(entry) = self
            .0
            .iter_mut()
            .find(|entry| entry.request_id == request_id)
        {
            entry.status = Status::Answered(answer);
        }
    }
}

#[cfg(test)]
mod tests {
    use protocol::{ControlOutcome, ControlReason};

    use super::*;

    fn print(message: &str) -> Fingerprint {
        Fingerprint {
            operation: ControlOperation::Append,
            message_hash: protocol::sha256_hex(message.as_bytes()),
            after_round: None,
        }
    }

    #[test]
    fn repeated_ids_are_answered_from_the_window_and_reuse_is_detected() {
        let mut recent = Recent::default();
        assert_eq!(recent.register("a", print("x")), Registered::Fresh);
        assert_eq!(recent.register("a", print("x")), Registered::InFlight);
        assert_eq!(recent.register("a", print("y")), Registered::Reused);
        let answer = ControlAnswer::bare(ControlOutcome::Rejected, ControlReason::Closing);
        recent.record("a", answer.clone());
        assert_eq!(
            recent.register("a", print("x")),
            Registered::Answered(answer)
        );
    }

    #[test]
    fn a_changed_message_or_after_round_is_a_reused_id() {
        let mut recent = Recent::default();
        let first = print("a");
        let second = print("b");
        assert_eq!(recent.register("a", first), Registered::Fresh);
        assert_eq!(
            recent.register("a", second),
            Registered::Reused,
            "the same ID with another message is a different request"
        );
        let mut guarded = print("x");
        guarded.after_round = Some(2);
        assert_eq!(
            recent.register("a", guarded),
            Registered::Reused,
            "the after-round guard is part of the request identity"
        );
    }

    #[test]
    fn the_window_keeps_only_the_most_recent_ids() {
        let mut recent = Recent::default();
        for index in 0..=RECENT_REQUESTS {
            assert_eq!(
                recent.register(&format!("r{index}"), print("x")),
                Registered::Fresh
            );
        }
        let bytes = serde_json::to_vec(&recent).unwrap();
        let mut recent: Recent = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(recent.0.len(), RECENT_REQUESTS);
        assert_eq!(recent.register("r1", print("x")), Registered::InFlight);
        assert_eq!(recent.register("r1", print("y")), Registered::Reused);
        assert_eq!(
            recent.register("r0", print("x")),
            Registered::Fresh,
            "evicted"
        );
        assert_eq!(recent.register("r2", print("x")), Registered::InFlight);
    }
}
