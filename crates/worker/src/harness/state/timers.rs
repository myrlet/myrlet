//! Timer handling for [`Machine`]: bounded native response and reconciliation timeouts.

use protocol::{ControlOutcome, ControlReason};

use super::{running_correlation, Action, Machine, Op, Purpose, Timer, RECONCILE_BOUND};

impl Machine {
    pub(super) fn on_timer(&mut self, timer: Timer) {
        match timer {
            Timer::Response(op) => self.response_timed_out(op),
            Timer::Staged(op) => self.staged_timed_out(op),
            Timer::Reconcile(op) => self.reconcile_timed_out(op),
            Timer::CloseGrace => self.out.push(Action::Terminate),
        }
    }

    /// Reconcile a prompt whose native state was never established (no ACK, no start record,
    /// no settlement) once [`RECONCILE_BOUND`] has elapsed.
    ///
    /// A turn that native evidence established is left alone: its settlement (or the
    /// whole-execution timeout) ends it. An unresolved prompt ends the execution through the
    /// ordinary close path, exactly as control loss does, so Closing converges and Finish and
    /// Slot release follow. The prompt is never replayed and a missing ACK is never treated
    /// as settlement, and no Round is opened or settled from the uncertainty.
    fn reconcile_timed_out(&mut self, op: Op) {
        if !self.owns_turn(op) {
            // Native evidence reconciled this prompt (start or settlement); nothing to do.
            return;
        }
        tracing::warn!("native prompt state was never established; ending the execution");
        self.control_lost = true;
        self.start_closing();
        self.advance();
    }

    /// A staged preparatory write (ACP `session/load`) was not answered in time: the actual
    /// prompt was never delivered, so answer honestly as uncertain and keep the prompt's
    /// eventual resolution bounded by the reconcile timer.
    fn staged_timed_out(&mut self, op: Op) {
        let Some(flight) = self.inflight.get_mut(&op) else {
            return;
        };
        if !flight.staged || flight.timed_out {
            return;
        }
        flight.timed_out = true;
        let purpose = flight.purpose.clone();
        match purpose {
            Purpose::IdleAppend { call, .. } => {
                self.arm(Timer::Reconcile(op), RECONCILE_BOUND);
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
            }
            Purpose::Prompt => {
                self.arm(Timer::Reconcile(op), RECONCILE_BOUND);
            }
            _ => {}
        }
        self.advance();
    }

    fn response_timed_out(&mut self, op: Op) {
        let Some(flight) = self.inflight.get_mut(&op) else {
            return;
        };
        if flight.timed_out {
            return;
        }
        flight.timed_out = true;
        let consumed = flight.consumed;
        let purpose = flight.purpose.clone();
        match purpose {
            Purpose::Interrupt { call } => {
                self.pending_interrupt = None;
                self.interrupt_receipt_confirmed = false;
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
                if self.profile.interrupt_receipt_required {
                    self.control_lost = true;
                    self.start_closing();
                }
            }
            Purpose::Steer { call } => {
                if self.profile.steer_fallback_next_turn && !consumed {
                    // Claude Code may still queue the Steer and start the next native turn
                    // after the active turn ended. Keep the Round open until consumption or
                    // cancellation is observed (or a failed receipt closes the execution).
                    self.pending_steers.insert(op);
                }
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
            }
            Purpose::CleanupQueue => {
                // No clear acknowledgement: the stale Pi queue may still hold accepted
                // input. Never release Idle; make control unavailable and converge Close.
                self.control_lost = true;
                self.start_closing();
            }
            Purpose::WithdrawQueue { call } => {
                self.pending_interrupt = None;
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
            }
            Purpose::IdleAppend { call, .. } => {
                // A missing ACK is uncertainty, not settlement: the write may have started a
                // turn whose records have not been observed yet. Keep the turn active so no
                // later prompt overlaps it and no usable idle is advertised. A settlement or
                // a late definitive response reconciles it; if none ever arrives, this
                // prompt's reconciliation timer ends the execution through the ordinary
                // close path, so a Task with no whole-execution timeout cannot hang it.
                self.arm(Timer::Reconcile(op), RECONCILE_BOUND);
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
            }
            Purpose::Prompt => {
                // The startup prompt was written but never acknowledged. Its
                // turn stays active (no idle, no overlap); a start/settlement reconciles it,
                // and the reconciliation timer bounds the case where none ever arrives.
                self.arm(Timer::Reconcile(op), RECONCILE_BOUND);
            }
        }
        self.advance();
    }
}
