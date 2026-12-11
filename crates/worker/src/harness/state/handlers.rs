//! Transition rules of [`Machine`] for native records, write results and timers.

use protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{
    Action, Command, InFlight, Machine, NativeReply, Op, Purpose, Timer, Written, RESPONSE_BOUND,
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
                // The prompt never reached the Harness, so no turn started. Roll the turn
                // bookkeeping back and leave the usable execution available for the next
                // Append; nothing was applied.
                self.turn_active = false;
                self.turn_ready = false;
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    None,
                    Some(ControlReason::NativeDeliveryUnknown),
                );
            }
            _ => {}
        }
        self.advance();
    }

    pub(super) fn on_response(&mut self, op: Op, result: Result<NativeReply, String>) {
        let Some(InFlight { purpose, timed_out }) = self.inflight.remove(&op) else {
            return;
        };
        match purpose {
            Purpose::Prompt => match result {
                Ok(reply) if !reply.handled => {}
                Ok(_) => self.on_settled(),
                Err(error) => {
                    tracing::warn!(%error, "the Harness rejected a prompt; no turn started");
                    self.on_settled();
                }
            },
            // A prompt from settled manual idle is a new turn, not a settlement. A native
            // acceptance proves the turn started; a rejection that started no turn is not
            // a completed turn and must not manufacture one, but the still-usable execution
            // remains available for the next Append.
            Purpose::IdleAppend { call } if !timed_out => match result {
                Ok(reply) if !reply.handled => {
                    // The Harness acknowledged but started nothing (Pi `disposition: handled`).
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        Some(AppendDelivery::FollowUp),
                        None,
                    );
                    self.advance();
                }
                Ok(_) => {
                    self.reply(
                        call,
                        ControlOutcome::Accepted,
                        Some(AppendDelivery::FollowUp),
                        None,
                    );
                }
                Err(error) => {
                    tracing::warn!(%error, "the Harness rejected an idle append; no turn started");
                    self.turn_active = false;
                    self.turn_ready = false;
                    self.reply(
                        call,
                        ControlOutcome::Uncertain,
                        None,
                        Some(ControlReason::NativeRejected),
                    );
                    self.advance();
                }
            },
            Purpose::IdleAppend { call } => {
                // Timed out waiting for acceptance: the turn may or may not have started.
                self.turn_active = false;
                self.turn_ready = false;
                self.reply(
                    call,
                    ControlOutcome::Uncertain,
                    None,
                    Some(ControlReason::NativeDeliveryUnknown),
                );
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
    }

    pub(super) fn on_settled(&mut self) {
        self.turn_active = false;
        self.turn_ready = false;
        // Only the turn-starting prompt is cleared here. An idle Append's prompt stays until
        // its own answer arrives, so settlement can never look like an acknowledged append.
        self.inflight
            .retain(|_, flight| !matches!(flight.purpose, Purpose::Prompt));
        self.advance();
    }

    pub(super) fn on_timer(&mut self, timer: Timer) {
        match timer {
            Timer::Response(op) => self.response_timed_out(op),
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
            Purpose::Prompt => {}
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
