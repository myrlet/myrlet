//! Turn flow of [`Machine`]: starting turns, the end-of-turn decision
//! and closing.

use std::time::Duration;

use protocol::{CompletionPolicy, ControlOutcome, ControlReason};

use super::{
    anticipated_correlation, Action, Call, Command, InFlight, Machine, Op, Purpose, Timer,
    CLOSE_GRACE,
};

impl Machine {
    /// Issue a prompt that starts a new turn.
    ///
    /// The turn is active before the write, so no later prompt can overlap it; it stays
    /// owned by this prompt until a native turn-start record or settlement corroborates it.
    /// Writing the prompt is not execution evidence: no Round opens here.
    pub(super) fn begin_prompt(&mut self, purpose: Purpose, text: String) {
        self.turn_active = true;
        self.turn_ready = !self.profile.turn_id_required;
        self.next_op += 1;
        let op = self.next_op;
        self.track_prompt(op, purpose);
        self.out.push(Action::Native {
            op,
            command: Command::Prompt(text),
        });
    }

    /// Reattach the startup prompt without a native write. Replayed or live evidence
    /// disarms the existing reconciliation bound exactly as on an ordinary startup.
    pub fn resume_startup(&mut self) {
        self.track_prompt(self.next_op, Purpose::Prompt);
        self.arm(Timer::Reconcile(self.next_op), super::RECONCILE_BOUND);
    }

    /// Restore an idle Append whose request checkpoint survived a crash but whose Round
    /// did not. Native evidence may still open that Round with the exact request ID; without
    /// evidence, the ordinary reconciliation bound closes the uncertain execution.
    pub fn resume_idle_request(&mut self, request_id: String) {
        self.pending_idle_request = Some(request_id);
        self.turn_active = true;
        self.turn_ready = !self.profile.turn_id_required;
        self.interrupted_idle = false;
        self.optimistic_prompt = Some(self.next_op);
        self.arm(Timer::Reconcile(self.next_op), super::RECONCILE_BOUND);
    }

    fn track_prompt(&mut self, op: super::Op, purpose: Purpose) {
        self.optimistic_prompt = Some(op);
        if matches!(purpose, Purpose::IdleAppend { .. }) {
            self.pending_idle_op = Some(op);
        }
        self.inflight.insert(
            op,
            InFlight {
                purpose,
                timed_out: false,
                consumed: false,
                staged: false,
            },
        );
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

    /// End-of-turn bookkeeping: wait for Pi's queue, or close.
    ///
    /// Under `auto` (or once a graceful Close is latched) a settled execution with no accepted
    /// work settles its open Round and begins closing. Under `manual` it instead settles the
    /// Round to an actionable Idle and remains live for the next explicit Append; the same
    /// serialized loop keeps listening to native records, control, timers and process exit,
    /// so nothing is polled or held artificially.
    pub(super) fn advance(&mut self) {
        if !self.started || self.closing || self.ended || self.turn_active {
            return;
        }
        if self.profile.interrupt_receipt_required
            && self.interrupt_aborted_observed
            && self.pending_interrupt.is_some()
            && !self.interrupt_receipt_confirmed
        {
            // An observed aborted result still awaits its validated native receipt. Ordinary
            // settlement here would close the Round before settle_interrupted can record it.
            return;
        }
        let busy = self
            .inflight
            .values()
            .any(|flight| !flight.timed_out && flight.purpose.may_add_work())
            || !self.pending_steers.is_empty();
        if busy {
            return;
        }
        if self.native_queued > 0 {
            return;
        }
        if self.control_lost {
            // Uncertainty, not a durable Idle boundary: no settlement here.
            self.start_closing();
            return;
        }
        if self.close_requested {
            // Close keeps its independent contract: after the active turn and accepted
            // Steers/queue drain, it settles closed without waiting for child completion.
            self.settle_round(protocol::RoundEndReason::Closed);
            self.start_closing();
            return;
        }
        if self.children_pending() {
            // The foreground turn finished, but an explicitly tracked child agent is active.
            return;
        }
        if self.completion_policy == CompletionPolicy::Auto && !self.interrupted_idle {
            // Ordinary completion is a genuine Idle settlement; Auto then closes instead
            // of exposing an intermediate Idle Task status.
            self.settle_round(protocol::RoundEndReason::Idle);
            self.start_closing();
        } else {
            // Manual and not closed, or an Auto Task still in post-Interrupt idle: settle the
            // Round to a genuine actionable Idle and stay live for the next explicit input.
            self.settle_round(protocol::RoundEndReason::Idle);
        }
    }

    /// Whether the execution is genuinely settled and available for a new turn: no active
    /// turn, no optimistic prompt still unaccounted for, no natively queued message, and no
    /// in-flight operation that may still add work. A merely inactive turn is not enough;
    /// `advance` is the single place that drains that state first.
    pub(super) fn is_usable_idle(&self) -> bool {
        if !self.started
            || self.closing
            || self.close_requested
            || self.ended
            || self.control_lost
            || self.turn_active
            || self.pending_interrupt.is_some()
            || self.optimistic_prompt.is_some()
        {
            return false;
        }
        if self.native_queued > 0 || !self.pending_steers.is_empty() || self.children_pending() {
            return false;
        }
        !self
            .inflight
            .values()
            .any(|flight| !flight.timed_out && flight.purpose.may_add_work())
    }

    /// Whether an idle prompt is already outstanding, so no second one may start.
    pub(super) fn optimistic_prompt_taken(&self) -> bool {
        self.optimistic_prompt.is_some()
    }

    /// Start the next native turn from a settled manual idle with an appended message.
    ///
    /// The same process, native Session and execution are reused: the codec frames this as an
    /// ordinary prompt on the existing thread/session, never a bootstrap or resume. The answer
    /// follows the prompt's native outcome, so a rejected prompt is not reported as accepted.
    /// The message is accepted for the anticipated next Round; the Round itself opens only on
    /// the native evidence that proves work started.
    pub(super) fn start_idle_append(&mut self, call: Call, request_id: &str, text: String) {
        self.pending_idle_request = Some(request_id.to_owned());
        if let Some(pending) = self.calls.get_mut(&call) {
            pending.correlation =
                anticipated_correlation(self.open_round.or(Some(self.next_round)));
        }
        // Accepted idle input stays `idle`. The Round opens only on native evidence,
        // which moves the Task directly to `running`. Control already answered the Append.
        self.begin_prompt(
            Purpose::IdleAppend {
                call,
                request_id: request_id.to_owned(),
            },
            text,
        );
    }

    pub(super) fn on_steer_consumed(&mut self, op: Op) {
        let mut tracked = self.pending_steers.remove(&op);
        // Mark an in-flight (for example timed-out) Steer consumed as well, so a delayed
        // acceptance response cannot re-arm a pending entry for already consumed input.
        if let Some(flight) = self.inflight.get_mut(&op) {
            if matches!(flight.purpose, Purpose::Steer { .. }) {
                tracked |= !flight.consumed;
                flight.consumed = true;
            }
        }
        // Consumption may arrive just before the next native turn's start record (Claude
        // Code emits command_lifecycle before system/init). Never settle the Round from
        // an intervening ACK or timeout before the continuation's terminal record.
        if tracked && self.profile.steer_fallback_next_turn && self.open_round.is_some() {
            self.turn_active = true;
        }
    }

    pub(super) fn on_steer_cancelled(&mut self, op: Op) {
        self.pending_steers.remove(&op);
        if let Some(InFlight {
            purpose: Purpose::Steer { call },
            ..
        }) = self.inflight.get(&op)
        {
            let call = *call;
            self.inflight.remove(&op);
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::NoActiveTurn),
            );
        }
        self.advance();
    }

    /// Withdraw Pi's stale native queue through a tracked command whose success or
    /// explicit empty-queue evidence is required before pending state is cleared or Idle is
    /// released. One cleanup is enough while another is already outstanding.
    pub(super) fn withdraw_stale_queue(&mut self) {
        if self
            .inflight
            .values()
            .any(|flight| matches!(flight.purpose, Purpose::CleanupQueue))
        {
            return;
        }
        self.issue(Purpose::CleanupQueue, Command::ClearQueue);
    }
}
