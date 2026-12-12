//! Turn flow of [`Machine`]: starting turns, the end-of-turn decision, holding messages
//! and closing.

use std::time::Duration;

use protocol::{AppendDelivery, CompletionPolicy, ControlOutcome, ControlReason};

use super::{
    Action, Call, Command, InFlight, Machine, Purpose, Timer, CLOSE_GRACE, MAX_HELD_MESSAGES,
    SETTLE_RECHECK,
};

impl Machine {
    /// Issue a prompt that starts a new turn.
    ///
    /// The turn is active before the write, so no later prompt can overlap it; it stays
    /// owned by this prompt until a native turn-start record or settlement corroborates it.
    pub(super) fn begin_turn(&mut self, purpose: Purpose, text: String) {
        self.turn_active = true;
        self.turn_ready = !self.profile.turn_id_required;
        self.next_op += 1;
        let op = self.next_op;
        self.optimistic_prompt = Some(op);
        self.inflight.insert(
            op,
            InFlight {
                purpose,
                timed_out: false,
            },
        );
        self.out.push(Action::Native {
            op,
            command: Command::Prompt(text),
        });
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
    ///
    /// Under `auto` (or once a graceful Close is latched) a settled execution with no accepted
    /// work begins closing. Under `manual` it instead remains live and idle for the next
    /// explicit Append; the same serialized loop keeps listening to native records, control,
    /// timers and process exit, so nothing is polled or held artificially.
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
        if let Some(text) = self.held.pop_front() {
            self.begin_turn(Purpose::Prompt, text);
        } else if self.native_queued > 0 {
            self.arm(Timer::SettleRecheck, SETTLE_RECHECK);
        } else if self.close_requested || self.completion_policy == CompletionPolicy::Auto {
            self.start_closing();
        }
        // Manual and not closed: the settled execution stays idle and available.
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
        self.held.push_back(text);
        self.reply(
            call,
            ControlOutcome::Accepted,
            Some(AppendDelivery::FollowUp),
            Some(ControlReason::HeldByWorker),
        );
    }

    /// Whether the execution is genuinely settled and available for a new turn: no active
    /// turn, no natively queued or Worker-held message, and no in-flight operation that may
    /// still add work. A merely inactive turn is not enough; `advance` is the single place
    /// that drains that state first.
    pub(super) fn is_usable_idle(&self) -> bool {
        if !self.started || self.closing || self.close_requested || self.ended || self.turn_active {
            return false;
        }
        if !self.held.is_empty() || self.native_queued > 0 {
            return false;
        }
        !self
            .inflight
            .values()
            .any(|flight| !flight.timed_out && flight.purpose.may_add_work())
    }

    /// Start the next native turn from a settled manual idle with an appended message.
    ///
    /// The same process, native Session and execution are reused: the codec frames this as an
    /// ordinary prompt on the existing thread/session, never a bootstrap or resume. The answer
    /// follows the prompt's native outcome, so a rejected prompt is not reported as accepted.
    pub(super) fn start_idle_append(&mut self, call: Call, text: String) {
        self.begin_turn(Purpose::IdleAppend { call }, text);
    }
}
