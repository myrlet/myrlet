//! Transition rules of [`Machine`] for Append and Close requests.

use protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{running_correlation, Call, Command, Machine, PendingAnswer, Purpose};

impl Machine {
    pub(super) fn on_append(
        &mut self,
        call: Call,
        request_id: &str,
        text: String,
        delivery: Option<AppendDelivery>,
        after_round: Option<u32>,
    ) {
        self.calls.insert(
            call,
            PendingAnswer {
                request_id: request_id.to_owned(),
                correlation: running_correlation(self.open_round),
            },
        );
        let steer = delivery == Some(AppendDelivery::Steer);
        // The Hub rejects a blank message before relaying, so this is a contract guard for
        // a malformed payload rather than an ordinary client path.
        if text.trim().is_empty() {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                None,
                Some(ControlReason::NotSupported),
            );
            return;
        }
        if steer && !self.profile.steer {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                None,
                Some(ControlReason::NotSupported),
            );
            return;
        }
        if self.close_requested || self.closing || self.control_lost {
            self.reply(
                call,
                ControlOutcome::Rejected,
                None,
                Some(ControlReason::Closing),
            );
            return;
        }
        // The optional compare-and-act guard is enforced at this serialized boundary against
        // the actually usable idle or running Round, never against an earlier idle.
        if !self.guard_matches(after_round) {
            self.reply(
                call,
                ControlOutcome::Rejected,
                None,
                Some(ControlReason::RoundMismatch),
            );
            return;
        }
        if !self.turn_active {
            if steer {
                self.reply(
                    call,
                    ControlOutcome::Rejected,
                    None,
                    Some(ControlReason::NoActiveTurn),
                );
                return;
            }
            if self.is_usable_idle() && !self.optimistic_prompt_taken() {
                self.start_idle_append(call, request_id, text);
                self.advance();
            } else {
                self.reply(
                    call,
                    ControlOutcome::Rejected,
                    None,
                    Some(ControlReason::ControlBusy),
                );
            }
            return;
        }
        if steer && !self.turn_ready {
            self.reply(
                call,
                ControlOutcome::Rejected,
                None,
                Some(ControlReason::NoActiveTurn),
            );
            return;
        }
        if steer {
            self.issue(Purpose::Steer { call }, Command::Steer(text));
        } else if self.profile.native_follow_up {
            self.issue(Purpose::FollowUp { call }, Command::FollowUp(text));
        } else {
            // While a turn runs, a follow-up stays in the same Round; an unsupported one is
            // rejected without opening a boundary.
            self.reply(
                call,
                ControlOutcome::Unsupported,
                None,
                Some(ControlReason::NotSupported),
            );
        }
    }

    /// Latch a graceful Close and stop accepting new Appends.
    ///
    /// The answer acknowledges the request, never Finish, and it names the running Round
    /// because the close itself starts no new work. An idle execution with nothing accepted
    /// begins closing immediately; a running one drains its current turn and any already
    /// accepted follow-ups through the ordinary `advance` path. A repeated Close is
    /// idempotent: it never reopens or interrupts the execution.
    pub(super) fn on_close(&mut self, call: Call, request_id: &str) {
        self.calls.insert(
            call,
            PendingAnswer {
                request_id: request_id.to_owned(),
                correlation: running_correlation(self.open_round),
            },
        );
        if self.ended {
            self.reply(
                call,
                ControlOutcome::Unavailable,
                None,
                Some(ControlReason::NoLiveExecution),
            );
            return;
        }
        let first = !self.close_requested;
        self.close_requested = true;
        // Publish the serialized transition before waking the caller (#301). A repeated Close
        // is idempotent and publishes no second Closing.
        if first {
            self.announce_closing();
        }
        self.reply(call, ControlOutcome::Accepted, None, None);
        self.advance();
    }
}
