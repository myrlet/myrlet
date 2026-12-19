//! Transition rules of [`Machine`] for native records, writes and turn state.

use protocol::{ControlOutcome, ControlReason};

use super::{
    running_correlation, Command, InFlight, Machine, NativeReply, Op, Purpose, Timer, Written,
    RESPONSE_BOUND, STAGED_LOAD_BOUND,
};

impl Machine {
    pub(super) fn on_written(&mut self, op: Op, result: Written) {
        let Some((purpose, timed_out)) = self
            .inflight
            .get(&op)
            .map(|flight| (flight.purpose.clone(), flight.timed_out))
        else {
            return;
        };
        if result == Written::Staged {
            if let Some(flight) = self.inflight.get_mut(&op) {
                flight.staged = true;
            }
            self.arm(Timer::Staged(op), STAGED_LOAD_BOUND);
            return;
        }
        if result == Written::Ok {
            if let Some(flight) = self.inflight.get_mut(&op) {
                flight.staged = false;
            }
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
                Purpose::IdleAppend { call, .. } if self.profile.prompt_ack_on_write => {
                    // The actual prompt frame is on the pipe: delivery is acceptance, while
                    // the native terminal response still reconciles the turn. A staged
                    // `session/load` write never reaches this branch.
                    if !timed_out {
                        self.reply(
                            call,
                            ControlOutcome::Accepted,
                            None,
                            super::anticipated_correlation(
                                self.open_round.or(Some(self.next_round)),
                            ),
                        );
                    }
                    self.arm(Timer::Response(op), RESPONSE_BOUND);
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
            Purpose::CleanupQueue => {
                // The stale native queue could not be withdrawn: keep control unavailable
                // and converge through the ordinary close path.
                self.control_lost = true;
                self.start_closing();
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
            staged,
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
            Purpose::CleanupQueue => match result {
                Ok(_) => {
                    // The acknowledged clear_queue is authoritative for Pi's native queue.
                    self.pending_steers.clear();
                }
                Err(_) => {
                    // The stale native queue may still hold accepted input: never release
                    // Idle, mark control unavailable and converge through Close.
                    self.control_lost = true;
                    self.start_closing();
                }
            },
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
                    if staged {
                        // The staged session/load was refused before the prompt was sent.
                        self.reply(
                            call,
                            ControlOutcome::Rejected,
                            Some(ControlReason::NativeRejected),
                            running_correlation(self.open_round),
                        );
                    } else {
                        self.reply(
                            call,
                            ControlOutcome::Uncertain,
                            Some(ControlReason::NativeRejected),
                            running_correlation(self.open_round),
                        );
                    }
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
                    self.pending_steers.remove(&op);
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
                        // Pi accepted a queued steer after the target turn ended. Keep it
                        // pending until the tracked native clear is confirmed; nothing was
                        // injected into the ended turn and Idle must not be released early.
                        self.pending_steers.insert(op);
                        self.withdraw_stale_queue();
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
                    // A timed-out Claude Steer kept settlement blocked; a native rejection
                    // proves it did not enter the queue, so settlement may now proceed.
                    self.pending_steers.remove(&op);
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

    /// Explicitly tracked child agents changed. Only an already-open Round is gated; a late
    /// event after settlement neither opens a Round nor revives the settled one.
    pub(super) fn on_child_agents_changed(&mut self, active: usize) {
        if self.open_round.is_none() {
            return;
        }
        self.active_children = active;
        self.advance();
    }

    pub(super) fn on_queue_changed(&mut self, count: u32) {
        self.native_queued = count;
        if count == 0 && self.profile.withdraw_queued_before_interrupt {
            // Explicit queue-empty evidence proves Pi's stale queue is gone even before the
            // clear_queue response arrives; retire the cleanup so Idle can settle.
            let cleanups: Vec<Op> = self
                .inflight
                .iter()
                .filter(|(_, flight)| matches!(flight.purpose, Purpose::CleanupQueue))
                .map(|(op, _)| *op)
                .collect();
            if !cleanups.is_empty() {
                for op in cleanups {
                    self.inflight.remove(&op);
                }
                self.pending_steers.clear();
            }
        }
        self.advance();
    }
}
