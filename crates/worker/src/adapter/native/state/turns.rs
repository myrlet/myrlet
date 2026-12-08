//! Turn flow of [`Machine`]: starting turns, the end-of-turn decision, holding messages
//! and closing.

use std::time::Duration;

use myrlet_protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{
    Action, Call, Command, Machine, Purpose, Timer, CLOSE_GRACE, MAX_HELD_MESSAGES, SETTLE_RECHECK,
};

impl Machine {
    /// Issue a prompt that starts a new turn.
    pub(super) fn begin_turn(&mut self, purpose: Purpose, text: String) {
        self.turn_active = true;
        self.turn_ready = !self.profile.turn_id_required;
        self.issue(purpose, Command::Prompt(text));
    }

    pub(super) fn arm(&mut self, timer: Timer, after: Duration) {
        self.out.push(Action::Arm { timer, after });
    }

    pub(super) fn start_closing(&mut self) {
        if self.closing {
            return;
        }
        self.closing = true;
        self.out.push(Action::CloseStdin);
        self.arm(Timer::CloseGrace, CLOSE_GRACE);
    }

    /// End-of-turn bookkeeping: start the next held message, wait for Pi's queue, or close.
    pub(super) fn advance(&mut self) {
        if !self.started || self.closing || self.ended || self.turn_active {
            return;
        }
        let busy = self
            .inflight
            .values()
            .any(|flight| !flight.timed_out && flight.purpose.may_add_work());
        if busy {
            return;
        }
        if let Some(text) = self.take_held_front() {
            self.begin_turn(Purpose::Next, text);
        } else if self.native_queued > 0 {
            self.arm(Timer::SettleRecheck, SETTLE_RECHECK);
        } else {
            self.start_closing();
        }
    }

    /// Hold an accepted follow-up for a later turn.
    pub(super) fn hold(&mut self, call: Call, text: String) {
        if self.held.len() >= MAX_HELD_MESSAGES {
            self.reply(
                call,
                ControlOutcome::Rejected,
                None,
                Some(ControlReason::QueueFull),
            );
            return;
        }
        self.push_held_back(text);
        self.reply(
            call,
            ControlOutcome::Accepted,
            Some(AppendDelivery::FollowUp),
            Some(ControlReason::HeldByWorker),
        );
    }
}
