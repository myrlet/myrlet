//! The bounded window of recent control request IDs for one native execution
//! (`worker-protocol.md#live-harness-control`, Correlation and staleness).

use std::collections::{HashMap, VecDeque};

use protocol::{AppendDelivery, ControlAnswer, ControlOperation};

/// Request IDs remembered per execution.
pub const RECENT_REQUESTS: usize = 128;

/// What identifies "the same request" behind one request ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fingerprint {
    pub operation: ControlOperation,
    /// The append message. Required for the only live operation.
    pub message: String,
    pub delivery: Option<AppendDelivery>,
    /// The compare-and-act Round guard, part of the request identity so a repeated ID with a
    /// different guard is a different request.
    pub after_round: Option<u32>,
}

/// The result of registering a mutating request ID before any native write.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Registered {
    /// A new ID: apply the request.
    Fresh,
    /// The same request was answered before: return its recorded answer.
    Answered(ControlAnswer),
    /// The same request is still being processed.
    InFlight,
    /// The ID was used for a different request.
    Reused,
}

#[derive(Debug)]
struct Entry {
    fingerprint: Fingerprint,
    answer: Option<ControlAnswer>,
}

#[derive(Debug, Default)]
pub struct Recent {
    order: VecDeque<String>,
    entries: HashMap<String, Entry>,
}

impl Recent {
    pub fn register(&mut self, request_id: &str, fingerprint: Fingerprint) -> Registered {
        if let Some(entry) = self.entries.get(request_id) {
            return if entry.fingerprint != fingerprint {
                Registered::Reused
            } else {
                entry
                    .answer
                    .clone()
                    .map_or(Registered::InFlight, Registered::Answered)
            };
        }
        if self.order.len() >= RECENT_REQUESTS {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
            }
        }
        self.order.push_back(request_id.to_owned());
        self.entries.insert(
            request_id.to_owned(),
            Entry {
                fingerprint,
                answer: None,
            },
        );
        Registered::Fresh
    }

    /// Record the final answer of a registered request.
    pub fn record(&mut self, request_id: &str, answer: ControlAnswer) {
        if let Some(entry) = self.entries.get_mut(request_id) {
            entry.answer = Some(answer);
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
            message: message.to_owned(),
            delivery: None,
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
    fn a_changed_delivery_or_after_round_is_a_reused_id() {
        let mut recent = Recent::default();
        let mut steer = print("x");
        steer.delivery = Some(AppendDelivery::Steer);
        let mut follow = print("x");
        follow.delivery = Some(AppendDelivery::FollowUp);
        assert_eq!(recent.register("a", steer), Registered::Fresh);
        assert_eq!(
            recent.register("a", follow),
            Registered::Reused,
            "the same ID with another delivery is a different request"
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
        assert_eq!(
            recent.register("r0", print("x")),
            Registered::Fresh,
            "evicted"
        );
        assert_eq!(recent.register("r2", print("x")), Registered::InFlight);
    }
}
