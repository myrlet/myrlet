//! Transition rules of [`Machine`] for native records, write results and timers.

use myrlet_protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{
    Action, Command, InFlight, Machine, NativeReply, Op, Pause, Purpose, Timer, Written,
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
                // The interrupt is confirmed by settlement, not by its response.
                Purpose::Interrupt => {
                    self.inflight.remove(&op);
                }
                Purpose::Startup | Purpose::Next | Purpose::Resume { .. }
                    if !self.profile.acks_prompt =>
                {
                    // Claude acknowledges no user message: the handover is the acceptance.
                    self.on_response(op, Ok(NativeReply::default()));
                }
                _ => self.arm(Timer::Response(op), RESPONSE_BOUND),
            }
            return;
        }
        self.inflight.remove(&op);
        match purpose {
            Purpose::Steer { call } if result == Written::NoActiveTurn => {
                self.reply(
                    call,
                    ControlOutcome::Rejected,
                    None,
                    Some(ControlReason::NoActiveTurn),
                );
            }
            Purpose::Resume {
                call,
                popped,
                appended,
            } => {
                // A failed write is ambiguous: the Harness may have received a partial line
                // (which its line framing discards) or nothing. Never drop accepted work:
                // put the popped message back and remove exactly the appended Resume text,
                // then clear `resuming` so a retry is not blocked by stale state. The
                // driver closes the control channel after a failed write, so this restore
                // cannot double-deliver a truncated frame.
                if let Some(id) = appended {
                    self.remove_held(id);
                }
                if let Some(text) = popped {
                    self.push_held_front(text);
                }
                if let Pause::Paused { resuming, .. } = &mut self.pause {
                    *resuming = false;
                }
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    None,
                    Some(ControlReason::NativeDeliveryUnknown),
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
            Purpose::Interrupt => {
                // Retried once a native turn id is known.
                if let Pause::Pending { interrupt_sent, .. } = &mut self.pause {
                    *interrupt_sent = false;
                }
            }
            Purpose::ClearForPause => self.abandon_pause(ControlReason::NativeDeliveryUnknown),
            _ => {}
        }
        self.advance();
    }

    pub(super) fn on_response(&mut self, op: Op, result: Result<NativeReply, String>) {
        let Some(InFlight { purpose, timed_out }) = self.inflight.remove(&op) else {
            return;
        };
        match purpose {
            Purpose::Startup | Purpose::Next => match result {
                Ok(reply) if !reply.handled => {}
                Ok(_) => self.on_settled(),
                Err(error) => {
                    tracing::warn!(%error, "the Harness rejected a prompt; no turn started");
                    self.on_settled();
                }
            },
            Purpose::Resume {
                call,
                popped,
                appended,
            } => match result {
                Ok(reply) => {
                    self.pause = Pause::None;
                    self.turn_active = true;
                    self.turn_ready = self.turn_ready || !self.profile.turn_id_required;
                    if !timed_out {
                        self.reply(call, ControlOutcome::Accepted, None, None);
                    }
                    if reply.handled {
                        self.on_settled();
                    }
                }
                Err(_) => {
                    // Roll back by identity: a Follow-up accepted while this response was
                    // in flight must stay queued behind the restored message.
                    if let Some(id) = appended {
                        self.remove_held(id);
                    }
                    if let Some(text) = popped {
                        self.push_held_front(text);
                    }
                    if let Pause::Paused { resuming, .. } = &mut self.pause {
                        *resuming = false;
                    }
                    if !timed_out {
                        self.reply(
                            call,
                            ControlOutcome::Uncertain,
                            None,
                            Some(ControlReason::NativeRejected),
                        );
                    }
                }
            },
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
                    self.push_held_back(text);
                }
                Err(_) => self.hold(call, text),
            },
            Purpose::ClearForPause => match result {
                Ok(reply) => {
                    self.restore_cleared(reply.cleared);
                    self.maybe_interrupt();
                }
                // The queue was not withdrawn, so interrupting could restart its messages.
                Err(_) => self.abandon_pause(ControlReason::NativeRejected),
            },
            Purpose::ClearForRecovery => match result {
                Ok(reply) => self.restore_cleared(reply.cleared),
                Err(_) => self.start_closing(),
            },
            Purpose::Interrupt => {}
        }
        self.advance();
    }

    pub(super) fn on_turn_started(&mut self) {
        self.turn_active = true;
        self.turn_ready = true;
        // A native turn running while paused is continuation (for example a Resume whose
        // response timed out): the wait ends.
        if matches!(self.pause, Pause::Paused { .. }) {
            self.pause = Pause::None;
        }
        self.maybe_interrupt();
    }

    pub(super) fn on_settled(&mut self) {
        self.turn_active = false;
        self.turn_ready = false;
        self.inflight
            .retain(|_, flight| !matches!(flight.purpose, Purpose::Startup | Purpose::Next));
        match self.pause {
            Pause::Pending {
                deadline_ms, call, ..
            } => {
                // The interrupted turn ended (or completed on its own): paused either way.
                self.pause = Pause::Paused {
                    deadline_ms,
                    resuming: false,
                };
                if let Some(call) = call {
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        None,
                        self.profile.pause_caveat,
                    );
                }
            }
            Pause::Paused { .. } => {}
            Pause::None => self.advance(),
        }
    }

    pub(super) fn on_timer(&mut self, timer: Timer) {
        match timer {
            Timer::Response(op) => self.response_timed_out(op),
            Timer::PauseConfirm(gen) => {
                if let Pause::Pending {
                    gen: current, call, ..
                } = &mut self.pause
                {
                    if *current == gen {
                        if let Some(call) = call.take() {
                            // Still pending: a later settlement pauses.
                            self.reply(
                                call,
                                ControlOutcome::Uncertain,
                                None,
                                Some(ControlReason::InterruptUnconfirmed),
                            );
                        }
                        self.maybe_interrupt();
                    }
                }
            }
            Timer::CloseGrace => self.out.push(Action::Terminate),
            Timer::SettleRecheck => {
                let recovering = self
                    .inflight
                    .values()
                    .any(|flight| flight.purpose == Purpose::ClearForRecovery);
                let idle = !self.turn_active && self.pause == Pause::None && !self.closing;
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

    fn response_timed_out(&mut self, op: Op) {
        let Some(flight) = self.inflight.get_mut(&op) else {
            return;
        };
        if flight.timed_out {
            return;
        }
        flight.timed_out = true;
        match flight.purpose.clone() {
            Purpose::Resume { call, .. } => {
                // The answer may still arrive; keep the operation in flight (marked timed
                // out) so a late rejection or success is applied to the same call.
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    None,
                    Some(ControlReason::NativeDeliveryUnknown),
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
            Purpose::ClearForPause => {
                // A late answer still returns the withdrawn texts to the held queue.
                self.abandon_pause(ControlReason::NativeDeliveryUnknown);
            }
            Purpose::ClearForRecovery => {
                self.inflight.remove(&op);
                self.start_closing();
            }
            Purpose::Startup | Purpose::Next | Purpose::Interrupt => {}
        }
        self.advance();
    }

    /// The queue withdrawal before a Pi Pause was not confirmed: answer `uncertain` and do
    /// not claim a Pause (nothing interrupts the turn).
    fn abandon_pause(&mut self, reason: ControlReason) {
        if let Pause::Pending { call, .. } = self.pause {
            self.pause = Pause::None;
            if let Some(call) = call {
                self.reply(call, ControlOutcome::Uncertain, None, Some(reason));
            }
        }
    }

    /// Send the pending Pause's interrupt once it can address the active turn.
    pub(super) fn maybe_interrupt(&mut self) {
        let clearing = self
            .inflight
            .values()
            .any(|flight| flight.purpose == Purpose::ClearForPause && !flight.timed_out);
        let ready = self.turn_active && self.turn_ready && !clearing;
        if let Pause::Pending { interrupt_sent, .. } = &mut self.pause {
            if !*interrupt_sent && ready {
                *interrupt_sent = true;
                self.issue(Purpose::Interrupt, Command::Interrupt);
            }
        }
    }

    /// Natively queued texts withdrawn by `clear_queue` run before anything held later.
    fn restore_cleared(&mut self, cleared: Vec<String>) {
        for text in cleared.into_iter().rev() {
            self.push_held_front(text);
        }
        self.native_queued = 0;
    }
}
