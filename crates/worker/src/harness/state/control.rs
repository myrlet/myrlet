//! Transition rules of [`Machine`] for Append and Close requests.

use protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{Call, Command, Machine, Purpose};

impl Machine {
    pub(super) fn on_append(&mut self, call: Call, text: String, delivery: Option<AppendDelivery>) {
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
        if self.close_requested || self.closing {
            self.reply(
                call,
                ControlOutcome::Rejected,
                None,
                Some(ControlReason::Closing),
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
            // A settled manual execution starts the next turn directly. While the execution
            // is not yet genuinely idle (a natively queued message or a pending recovery),
            // hold the message and let `advance` drain that work first, preserving the
            // existing queue/recovery ordering for both policies.
            if self.is_usable_idle() {
                self.start_idle_append(call, text);
                self.advance();
            } else {
                self.hold(call, text);
                self.advance();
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
            let purpose = Purpose::FollowUp {
                call,
                text: text.clone(),
            };
            self.issue(purpose, Command::FollowUp(text));
        } else {
            self.hold(call, text);
        }
    }

    /// Latch a graceful Close and stop accepting new Appends.
    ///
    /// The answer acknowledges the request, never Finish. An idle execution with nothing
    /// accepted begins closing immediately; a running one drains its current turn and any
    /// already accepted follow-ups through the ordinary `advance` path. A repeated Close is
    /// idempotent: it never reopens or interrupts the execution.
    pub(super) fn on_close(&mut self, call: Call) {
        if self.ended {
            self.reply(
                call,
                ControlOutcome::Unavailable,
                None,
                Some(ControlReason::NoLiveExecution),
            );
            return;
        }
        self.close_requested = true;
        self.reply(call, ControlOutcome::Accepted, None, None);
        self.advance();
    }
}
