//! Settlement and interruption bookkeeping for [`Machine`].

use protocol::{ControlOutcome, ControlReason, RoundEndReason};

use super::{running_correlation, Machine, Purpose};

impl Machine {
    pub(super) fn on_settled(&mut self, interrupted: bool) {
        // The settling record can itself be the first evidence of the Round (a turn that
        // started and ended between observations). Open it before it is settled.
        self.ensure_round();
        self.turn_active = false;
        self.turn_ready = false;
        // Settlement is authoritative for the turn it ends, including an optimistic one.
        self.optimistic_prompt = None;
        // Keep an Interrupt operation alive while its required native receipt is still
        // outstanding so an aborted result arriving first can be completed when it arrives.
        let await_receipt = interrupted
            && self.profile.interrupt_receipt_required
            && self.pending_interrupt.is_some()
            && !self.interrupt_receipt_confirmed;
        // Only the turn-starting prompt and source interrupt are cleared here. An idle
        // Append's prompt stays until its own answer arrives, so settlement can never look
        // like an acknowledged append.
        self.inflight.retain(|_, flight| match &flight.purpose {
            Purpose::Prompt | Purpose::WithdrawQueue { .. } => false,
            Purpose::Interrupt { .. } => await_receipt,
            _ => true,
        });
        if interrupted {
            if self.profile.interrupt_receipt_required {
                self.interrupt_aborted_observed = true;
                if !self.interrupt_receipt_confirmed {
                    if self.pending_interrupt.is_none() {
                        // Receipt failed or timed out before the aborted result; never
                        // release Idle, make control unavailable and converge through Close.
                        self.control_lost = true;
                        self.start_closing();
                    }
                    return;
                }
            }
            if self.background_pending() {
                // The native turn aborted, but background work from this Round remains.
                // Pause cannot settle the Round to Idle while later background turns may
                // arrive; never report success and keep the same Round open.
                self.reject_interrupt_for_background();
                self.advance();
                return;
            }
            if !self.pending_steers.is_empty() && self.pending_interrupt.is_none() {
                // The native turn aborted, but its interrupt was not confirmed for the
                // pending native queue. Never release Idle while that queue may still
                // deliver an old message into the next Append.
                self.control_lost = true;
                self.start_closing();
                return;
            }
            self.settle_interrupted();
            return;
        }
        // The turn finished normally before any interrupt was observed: record its actual
        // ending and resolve the racing interrupt as non-success, never relabel it.
        if let Some(call) = self.pending_interrupt.take() {
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::NoActiveTurn),
                running_correlation(self.open_round),
            );
        }
        self.interrupt_receipt_confirmed = false;
        self.interrupt_aborted_observed = false;
        if self.pending_background == 0 && self.background_tail {
            // The closing turn started by a drained Claude Code background snapshot just
            // settled; its result belongs to this same Round and may now drain it.
            self.background_tail = false;
        }
        // An ordinary settlement clears the interruption context; normal completion policy
        // applies to the next subsequent Round.
        if self.profile.steer_fallback_next_turn {
            // Claude Code queues a steer that missed its active turn and starts the next
            // native turn in the same Session. Keep the Round open so that turn is not
            // orphaned and remains attributed to this Round.
        } else if !self.pending_steers.is_empty() {
            if self.profile.withdraw_queued_before_interrupt {
                // Pi: keep the pending state and the Round open until a tracked clear is
                // acknowledged or explicit queue-empty evidence arrives; a failed clear
                // makes control unavailable and converges through Close.
                self.withdraw_stale_queue();
            } else {
                self.pending_steers.clear();
            }
        }
        self.advance();
    }

    /// Resolve a native interrupted turn without accepting Pause while background work
    /// remains. The Round stays open for the same execution; no false interrupted Idle.
    pub(super) fn reject_interrupt_for_background(&mut self) {
        self.interrupt_receipt_confirmed = false;
        self.interrupt_aborted_observed = false;
        self.pending_steers.clear();
        if let Some(call) = self.pending_interrupt.take() {
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::ControlBusy),
                running_correlation(self.open_round),
            );
        }
    }

    pub(super) fn settle_interrupted(&mut self) {
        // Both required confirmations (native receipt when required, and aborted terminal
        // event) are present. Clear withdrawn steers, settle the Round, and release the
        // pending Interrupt answer only after settlement is emitted.
        self.pending_steers.clear();
        let closed = self.open_round;
        self.interrupted_idle = true;
        self.interrupt_receipt_confirmed = false;
        self.interrupt_aborted_observed = false;
        self.settle_round(RoundEndReason::Interrupted);
        if let Some(call) = self.pending_interrupt.take() {
            if let Some(pending) = self.calls.get_mut(&call) {
                pending.correlation = running_correlation(closed);
            }
            self.reply(
                call,
                ControlOutcome::Accepted,
                None,
                running_correlation(closed),
            );
        }
        // An explicit Close accepted while the interrupted turn was still finishing
        // must now enter the close path instead of leaving the execution stranded.
        if self.close_requested || self.closing {
            self.start_closing();
            self.advance();
        }
    }
}
