//! Transition rules of [`Machine`] for native records, write results and timers.

use protocol::{ControlOutcome, ControlReason, RoundEndReason};

use super::{
    running_correlation, Action, Command, InFlight, Machine, NativeReply, Op, Purpose, Timer,
    Written, RECONCILE_BOUND, RESPONSE_BOUND,
};

impl Machine {
    pub(super) fn on_written(&mut self, op: Op, result: Written) {
        let Some(flight) = self.inflight.get(&op) else {
            return;
        };
        let purpose = flight.purpose.clone();
        if result == Written::Ok {
            match purpose {
                Purpose::Prompt if !self.profile.acks_prompt => {
                    // Claude acknowledges no user message, and handing the message to the pipe
                    // is not execution evidence: the turn stays active, but no Round opens.
                    self.corroborate_turn(op);
                    self.inflight.remove(&op);
                }
                Purpose::IdleAppend { call, .. } if !self.profile.acks_prompt => {
                    // The user message is on the native pipe; only a native record proves the
                    // turn ran. Delivery is the honest acceptance, with an anticipated Round.
                    self.corroborate_turn(op);
                    self.inflight.remove(&op);
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        None,
                        super::anticipated_correlation(self.open_round.or(Some(self.next_round))),
                    );
                }
                _ => self.arm(Timer::Response(op), RESPONSE_BOUND),
            }
            return;
        }
        self.inflight.remove(&op);
        // A failed or timed-out write closed the control pipe (see `Driver::write`), so the
        // native channel is lost: nothing more can be delivered or observed over it. This is
        // control loss, not a definitive native rejection on an intact pipe, so the execution
        // must enter the existing safe termination path rather than linger as usable idle.
        match purpose {
            Purpose::Interrupt { call } | Purpose::Steer { call }
                if result == Written::NoActiveTurn =>
            {
                if matches!(purpose, Purpose::Interrupt { .. }) {
                    self.pending_interrupt = None;
                }
                self.reply(
                    call,
                    ControlOutcome::Rejected,
                    Some(ControlReason::NoActiveTurn),
                    running_correlation(self.open_round),
                );
            }
            Purpose::Interrupt { call } | Purpose::Steer { call } => {
                if matches!(purpose, Purpose::Interrupt { .. }) {
                    self.pending_interrupt = None;
                }
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
            }
            Purpose::IdleAppend { call, .. } => {
                // The prompt never reached the Harness, so no turn started. Preserve the
                // uncertain delivery, roll the turn bookkeeping back, and end the execution.
                self.release_owned_turn(op);
                self.reject_idle(op, None);
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
            }
            Purpose::WithdrawQueue { call } => {
                // Queue withdrawal failed; the abort is not sent and the interrupt resolves
                // as uncertain without terminating the Harness.
                self.pending_interrupt = None;
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
            }
            Purpose::Prompt => {}
        }
        // Only a failed write means the pipe is gone; `NoActiveTurn` is a codec refusal with
        // the channel intact, so it must not force closing.
        if result == Written::Failed {
            self.control_lost = true;
            self.start_closing();
        }
        self.advance();
    }

    pub(super) fn on_response(&mut self, op: Op, result: Result<NativeReply, String>) {
        let Some(InFlight {
            purpose,
            timed_out,
            consumed,
        }) = self.inflight.remove(&op)
        else {
            return;
        };
        match purpose {
            Purpose::WithdrawQueue { call } => {
                // Only the still-pending interrupt may advance to abort, and only on a
                // successful, non-timed-out withdrawal response. A late reply after the
                // interrupt timed out or settled must never abort a later turn.
                if timed_out || self.pending_interrupt != Some(call) {
                    return;
                }
                match result {
                    Ok(_) => {
                        // The native queue withdrawal was acknowledged; queued steers were
                        // withdrawn, so they no longer block settlement.
                        self.pending_steers.clear();
                        // Only now issue the native abort that stops the active turn while
                        // preserving the Session.
                        self.issue(Purpose::Interrupt { call }, Command::Interrupt);
                    }
                    Err(_) => {
                        self.pending_interrupt = None;
                        self.reply(
                            call,
                            ControlOutcome::Rejected,
                            Some(ControlReason::NativeRejected),
                            running_correlation(self.open_round),
                        );
                    }
                }
            }
            Purpose::Prompt => match result {
                Ok(reply) if !reply.handled => {
                    // A native acceptance of the startup prompt proves the run started, but a
                    // late ACK after the turn already settled must not open a new Round.
                    if self.owns_turn(op) {
                        self.ensure_round();
                    }
                    self.corroborate_turn(op);
                }
                Ok(_) => {
                    // `handled` means no run started: no Round is opened or settled.
                    if self.owns_turn(op) {
                        self.no_run();
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "the Harness rejected a prompt; no turn started");
                    if self.owns_turn(op) {
                        self.no_run();
                    }
                }
            },
            // A prompt from settled idle is a new turn, not a settlement. A native
            // acceptance proves a run started, so it is execution evidence and opens the
            // anticipated Round; the request ID was recorded when the Append was accepted, so
            // the Round carries the exact correlation. A rejection that started no turn is
            // not a completed turn and must not manufacture one, but the still-usable
            // execution remains available for the next Append. Pi's `handled` disposition
            // means the Harness processed the command without starting a run (a slash or
            // extension command), so it is reported as a rejected input with no Round.
            Purpose::IdleAppend { call, request_id } if !timed_out => match result {
                Ok(reply) if reply.handled => {
                    // Definitive no-run: release the turn only while this prompt still owns
                    // it, so an older ACK can never clear a newer turn.
                    self.release_owned_turn(op);
                    self.reject_idle(op, Some(request_id));
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        None,
                        super::anticipated_correlation(self.open_round.or(Some(self.next_round))),
                    );
                    self.advance();
                }
                Ok(_) => {
                    // Native acceptance is execution evidence: open the Round before its own
                    // settlement can be observed, unless a newer turn already took ownership.
                    if self.owns_turn(op) {
                        self.ensure_round();
                    }
                    self.corroborate_turn(op);
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        None,
                        super::anticipated_correlation(self.open_round.or(Some(self.next_round))),
                    );
                }
                Err(error) => {
                    tracing::warn!(%error, "the Harness rejected an idle append; no turn started");
                    self.release_owned_turn(op);
                    self.reject_idle(op, Some(request_id));
                    self.reply(
                        call,
                        ControlOutcome::Uncertain,
                        Some(ControlReason::NativeRejected),
                        running_correlation(self.open_round),
                    );
                    // The input never started a run: report the no-start without a Round.
                    self.advance();
                }
            },
            Purpose::IdleAppend { request_id, .. } => {
                // Timed out waiting for acceptance: the request was already answered
                // `uncertain`, and absence of an ACK is uncertainty, never settlement, so
                // the turn stays active without evidence. A late response reconciles only
                // its own prompt: a definitive rejection or handled-no-run releases that
                // prompt's turn (letting a latched Close drain), while acceptance opens the
                // anticipated Round. It never erases a newer turn and is never replayed.
                match result {
                    Ok(reply) if reply.handled => {
                        self.release_owned_turn(op);
                        self.reject_idle(op, Some(request_id));
                    }
                    Ok(_) => {
                        if self.owns_turn(op) {
                            self.ensure_round();
                        }
                        self.corroborate_turn(op);
                    }
                    Err(_) => {
                        self.release_owned_turn(op);
                        self.reject_idle(op, Some(request_id));
                    }
                }
            }
            // A native interrupt command's response only confirms the command was received;
            // success is the explicit native interrupted terminal event and durable Round
            // settlement. For Claude Code a validated receipt is an independent required
            // fact and may arrive before or after the aborted terminal event.
            Purpose::Interrupt { call } if !timed_out => match result {
                Err(_) => {
                    self.pending_interrupt = None;
                    self.interrupt_receipt_confirmed = false;
                    self.reply(
                        call,
                        ControlOutcome::Rejected,
                        Some(ControlReason::NativeRejected),
                        running_correlation(self.open_round),
                    );
                    if self.profile.interrupt_receipt_required {
                        self.control_lost = true;
                        self.start_closing();
                    }
                }
                Ok(_) => {
                    if self.profile.interrupt_receipt_required {
                        self.interrupt_receipt_confirmed = true;
                        if self.interrupt_aborted_observed && self.pending_interrupt.is_some() {
                            self.settle_interrupted();
                        }
                    }
                }
            },
            Purpose::Interrupt { .. } => {}
            Purpose::Steer { call } => match result {
                Ok(reply) if reply.handled => {
                    if !timed_out {
                        self.reply(
                            call,
                            ControlOutcome::Rejected,
                            Some(ControlReason::NativeRejected),
                            running_correlation(self.open_round),
                        );
                    }
                }
                Ok(_) => {
                    if consumed {
                        // Consumption was observed before the acceptance response.
                        if !timed_out {
                            self.reply(
                                call,
                                ControlOutcome::Accepted,
                                None,
                                running_correlation(self.open_round),
                            );
                        }
                    } else if self.turn_active
                        || (self.profile.steer_fallback_next_turn
                            && !self.ended
                            && !self.interrupted_idle)
                    {
                        // The Harness accepted the native Steer. Acceptance is not
                        // consumption; the steer stays pending until consumption evidence
                        // or (for Claude Code) the next native turn in the same Round.
                        if !timed_out {
                            self.reply(
                                call,
                                ControlOutcome::Accepted,
                                None,
                                running_correlation(self.open_round),
                            );
                        }
                        self.pending_steers.insert(op);
                    } else if self.profile.withdraw_queued_before_interrupt {
                        // Pi accepted a queued steer after the target turn ended. Withdraw
                        // the stale native queue entry; nothing was injected into that turn.
                        self.issue_untracked(Command::ClearQueue);
                        if !timed_out {
                            self.reply(
                                call,
                                ControlOutcome::Rejected,
                                Some(ControlReason::NoActiveTurn),
                                running_correlation(self.open_round),
                            );
                        }
                    } else if !timed_out {
                        // Codex accepted the steer command, but the targeted turn ended
                        // before consumption was observed. It is not a successful injection.
                        self.reply(
                            call,
                            ControlOutcome::Uncertain,
                            Some(ControlReason::NativeDeliveryUnknown),
                            running_correlation(self.open_round),
                        );
                    }
                }
                Err(_) => {
                    if !timed_out {
                        self.reply(
                            call,
                            ControlOutcome::Rejected,
                            Some(ControlReason::NativeRejected),
                            running_correlation(self.open_round),
                        );
                    }
                }
            },
        }
        self.advance();
    }

    pub(super) fn on_turn_started(&mut self) {
        if self.is_usable_idle() && self.open_round.is_none() {
            return;
        }
        // A native turn-start record is the authoritative proof that actual work began.
        self.ensure_round();
        self.turn_active = true;
        self.turn_ready = true;
        // Native turn evidence now owns the active turn, not an optimistic prompt write.
        self.optimistic_prompt = None;
    }

    /// One native record that proves actual execution without changing turn state (for
    /// example a Claude assistant message). It opens the Round before the record's own work
    /// is attributed.
    pub(super) fn on_observation(&mut self) {
        self.ensure_round();
    }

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
        // An ordinary settlement clears the interruption context; normal completion policy
        // applies to the next subsequent Round.
        if self.profile.steer_fallback_next_turn {
            // Claude Code queues a steer that missed its active turn and starts the next
            // native turn in the same Session. Keep the Round open so that turn is not
            // orphaned and remains attributed to this Round.
        } else {
            if !self.pending_steers.is_empty() {
                if self.profile.withdraw_queued_before_interrupt {
                    // Pi: withdraw a stale steering queue entry so a later prompt cannot
                    // consume it as an unintended next turn.
                    self.issue_untracked(Command::ClearQueue);
                }
                self.pending_steers.clear();
            }
        }
        self.advance();
    }

    fn settle_interrupted(&mut self) {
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

    pub(super) fn on_timer(&mut self, timer: Timer) {
        match timer {
            Timer::Response(op) => self.response_timed_out(op),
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

    fn response_timed_out(&mut self, op: Op) {
        let Some(flight) = self.inflight.get_mut(&op) else {
            return;
        };
        if flight.timed_out {
            return;
        }
        flight.timed_out = true;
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
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    Some(ControlReason::NativeDeliveryUnknown),
                    running_correlation(self.open_round),
                );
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
