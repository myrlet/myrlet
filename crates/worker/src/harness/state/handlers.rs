//! Transition rules of [`Machine`] for native records, write results and timers.

use protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{
    Action, Command, InFlight, Machine, NativeReply, Op, Purpose, Timer, Written, RECONCILE_BOUND,
    RESPONSE_BOUND,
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
                    // Claude acknowledges no user message: the handover is the acceptance.
                    self.on_response(op, Ok(NativeReply::default()));
                }
                Purpose::IdleAppend { call } if !self.profile.acks_prompt => {
                    // The user message is on the native pipe; only the next settlement
                    // proves the turn ran. Delivery is the honest acceptance here.
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        Some(AppendDelivery::FollowUp),
                        None,
                    );
                    self.on_response(op, Ok(NativeReply::default()));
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
            Purpose::Steer { call } if result == Written::NoActiveTurn => {
                self.reply(
                    call,
                    ControlOutcome::Rejected,
                    None,
                    Some(ControlReason::NoActiveTurn),
                );
            }
            Purpose::Steer { call } | Purpose::FollowUp { call, .. } => {
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    None,
                    Some(ControlReason::NativeDeliveryUnknown),
                );
            }
            Purpose::IdleAppend { call } => {
                // The prompt never reached the Harness, so no turn started. Preserve the
                // uncertain delivery, roll the turn bookkeeping back, and end the execution.
                self.release_owned_turn(op);
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    None,
                    Some(ControlReason::NativeDeliveryUnknown),
                );
            }
            _ => {}
        }
        // Only a failed write means the pipe is gone; `NoActiveTurn` is a codec refusal with
        // the channel intact, so it must not force closing.
        if result == Written::Failed {
            self.start_closing();
        }
        self.advance();
    }

    pub(super) fn on_response(&mut self, op: Op, result: Result<NativeReply, String>) {
        let Some(InFlight { purpose, timed_out }) = self.inflight.remove(&op) else {
            return;
        };
        match purpose {
            Purpose::Prompt => match result {
                Ok(reply) if !reply.handled => self.corroborate_turn(op),
                Ok(_) => {
                    // `handled` means no run started, but the ACK may be older than a newer
                    // turn: settle only the turn this prompt still owns.
                    if self.owns_turn(op) {
                        self.on_settled();
                    }
                }
                Err(error) => {
                    tracing::warn!(%error, "the Harness rejected a prompt; no turn started");
                    if self.owns_turn(op) {
                        self.on_settled();
                    }
                }
            },
            // A prompt from settled manual idle is a new turn, not a settlement. A native
            // acceptance proves the turn started; a rejection that started no turn is not
            // a completed turn and must not manufacture one, but the still-usable execution
            // remains available for the next Append. Pi's `handled` disposition means the
            // Harness processed the command without starting a run (a slash or extension
            // command), so that prompt's turn never became active and must not leave the
            // machine stuck as `running`.
            Purpose::IdleAppend { call } if !timed_out => match result {
                Ok(reply) if reply.handled => {
                    // Definitive no-run: release the turn only while this prompt still owns
                    // it, so an older ACK can never clear a newer turn.
                    self.release_owned_turn(op);
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        Some(AppendDelivery::FollowUp),
                        None,
                    );
                    self.advance();
                }
                Ok(_) => {
                    // Native acceptance corroborates the turn this prompt started; its
                    // settlement (not this ACK) ends it.
                    self.corroborate_turn(op);
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        Some(AppendDelivery::FollowUp),
                        None,
                    );
                }
                Err(error) => {
                    tracing::warn!(%error, "the Harness rejected an idle append; no turn started");
                    self.release_owned_turn(op);
                    self.reply(
                        call,
                        ControlOutcome::Uncertain,
                        None,
                        Some(ControlReason::NativeRejected),
                    );
                    self.advance();
                }
            },
            Purpose::IdleAppend { .. } => {
                // Timed out waiting for acceptance: the request was already answered
                // `uncertain`, and absence of an ACK is uncertainty, never settlement, so
                // the turn stays active without evidence. A late response reconciles only
                // its own prompt: a definitive rejection or handled-no-run releases that
                // prompt's turn (letting a latched Close drain), while acceptance only
                // corroborates it. It never erases a newer turn and is never replayed.
                match result {
                    Ok(reply) if reply.handled => self.release_owned_turn(op),
                    Ok(_) => self.corroborate_turn(op),
                    Err(_) => self.release_owned_turn(op),
                }
            }
            Purpose::Steer { call } if !timed_out => match result {
                Ok(_) => self.reply(
                    call,
                    ControlOutcome::Accepted,
                    Some(AppendDelivery::Steer),
                    None,
                ),
                Err(_) => {
                    self.reply(
                        call,
                        ControlOutcome::Uncertain,
                        None,
                        Some(ControlReason::NativeRejected),
                    );
                }
            },
            Purpose::Steer { .. } => {}
            Purpose::FollowUp { call, text } => match result {
                Ok(_) if !timed_out => self.reply(
                    call,
                    ControlOutcome::Accepted,
                    Some(AppendDelivery::FollowUp),
                    None,
                ),
                Ok(_) => {}
                // The Harness refused to queue it: the Worker holds it for the next turn.
                Err(_) if timed_out => {
                    self.held.push_back(text);
                }
                Err(_) => self.hold(call, text),
            },
            Purpose::ClearForRecovery => match result {
                Ok(reply) => self.restore_cleared(reply.cleared),
                Err(_) => self.start_closing(),
            },
        }
        self.advance();
    }

    pub(super) fn on_turn_started(&mut self) {
        self.turn_active = true;
        self.turn_ready = true;
        // Native turn evidence now owns the active turn, not an optimistic prompt write.
        self.optimistic_prompt = None;
    }

    pub(super) fn on_settled(&mut self) {
        self.turn_active = false;
        self.turn_ready = false;
        // Settlement is authoritative for the turn it ends, including an optimistic one.
        self.optimistic_prompt = None;
        // Only the turn-starting prompt is cleared here. An idle Append's prompt stays until
        // its own answer arrives, so settlement can never look like an acknowledged append.
        self.inflight
            .retain(|_, flight| !matches!(flight.purpose, Purpose::Prompt));
        self.advance();
    }

    pub(super) fn on_timer(&mut self, timer: Timer) {
        match timer {
            Timer::Response(op) => self.response_timed_out(op),
            Timer::Reconcile(op) => self.reconcile_timed_out(op),
            Timer::CloseGrace => self.out.push(Action::Terminate),
            Timer::SettleRecheck => {
                let recovering = self
                    .inflight
                    .values()
                    .any(|flight| flight.purpose == Purpose::ClearForRecovery);
                let idle = !self.turn_active && !self.closing;
                if idle && self.native_queued > 0 && !recovering {
                    // Pi left accepted messages queued without running them: take them back
                    // so they are delivered as the next turn instead of being lost.
                    self.issue(Purpose::ClearForRecovery, Command::ClearQueue);
                } else {
                    self.advance();
                }
            }
        }
    }

    /// Reconcile a prompt whose native state was never established (no ACK, no start record,
    /// no settlement) once [`RECONCILE_BOUND`] has elapsed.
    ///
    /// A turn that native evidence established is left alone: its settlement (or the
    /// whole-execution timeout) ends it. An unresolved prompt ends the execution through the
    /// ordinary close path, exactly as control loss does, so Closing converges and Finish and
    /// Slot release follow. The prompt is never replayed and a missing ACK is never treated
    /// as settlement.
    fn reconcile_timed_out(&mut self, op: Op) {
        if !self.owns_turn(op) {
            // Native evidence reconciled this prompt (start or settlement); nothing to do.
            return;
        }
        tracing::warn!("native prompt state was never established; ending the execution");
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
        match flight.purpose.clone() {
            Purpose::Steer { call } | Purpose::FollowUp { call, .. } => {
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    None,
                    Some(ControlReason::NativeDeliveryUnknown),
                );
            }
            Purpose::IdleAppend { call } => {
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
                    None,
                    Some(ControlReason::NativeDeliveryUnknown),
                );
            }
            Purpose::ClearForRecovery => {
                self.inflight.remove(&op);
                self.start_closing();
            }
            Purpose::Prompt => {
                // The startup or Worker-held prompt was written but never acknowledged. Its
                // turn stays active (no idle, no overlap); a start/settlement reconciles it,
                // and the reconciliation timer bounds the case where none ever arrives.
                self.arm(Timer::Reconcile(op), RECONCILE_BOUND);
            }
        }
        self.advance();
    }

    /// Natively queued texts withdrawn by `clear_queue` run before anything held later.
    fn restore_cleared(&mut self, cleared: Vec<String>) {
        for text in cleared.into_iter().rev() {
            self.held.push_front(text);
        }
        self.native_queued = 0;
    }
}
