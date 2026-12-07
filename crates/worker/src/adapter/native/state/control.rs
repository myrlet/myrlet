//! Transition rules of [`Machine`] for Pause, Resume and Append requests.

use myrlet_protocol::{AppendDelivery, ControlOutcome, ControlReason};

use super::{Call, Command, Machine, Pause, Purpose, Timer, CONTINUE_TEXT, PAUSE_CONFIRM_BOUND};

impl Machine {
    pub(super) fn on_pause(&mut self, call: Call) {
        let rejected = if self.closing {
            Some(ControlReason::Closing)
        } else {
            match self.pause {
                Pause::Paused { .. } => Some(ControlReason::AlreadyPaused),
                Pause::Pending { .. } => Some(ControlReason::PausePending),
                Pause::None if !self.turn_active => Some(ControlReason::NoActiveTurn),
                Pause::None => None,
            }
        };
        if let Some(code) = rejected {
            self.reply(call, ControlOutcome::Rejected, None, Some(code));
            return;
        }
        self.pause_gen += 1;
        let gen = self.pause_gen;
        // The bounded wait starts when the Pause is sent, not when it is confirmed.
        self.pause = Pause::Pending {
            gen,
            deadline_ms: self.pause_deadline(),
            call: Some(call),
            interrupt_sent: false,
        };
        // Armed before any native write, so the confirmation bound counts from the request and
        // a slow queue withdrawal cannot push the answer past the native control bound.
        self.arm(Timer::PauseConfirm(gen), PAUSE_CONFIRM_BOUND);
        if self.profile.clear_queue_on_pause {
            // Pi continues queued messages after `abort`; withdraw them first.
            self.issue(Purpose::ClearForPause, Command::ClearQueue);
        } else {
            self.maybe_interrupt();
        }
    }

    pub(super) fn on_resume(&mut self, call: Call, message: Option<String>) {
        let expired = match self.pause {
            Pause::Pending { deadline_ms, .. } | Pause::Paused { deadline_ms, .. } => {
                self.now_ms >= deadline_ms
            }
            Pause::None => false,
        };
        let rejected = if expired {
            Some(ControlReason::WaitExpired)
        } else if self.closing {
            Some(ControlReason::Closing)
        } else {
            match self.pause {
                Pause::None => Some(ControlReason::NotPaused),
                Pause::Pending { .. } => Some(ControlReason::PausePending),
                Pause::Paused { resuming: true, .. } => Some(ControlReason::RequestInFlight),
                Pause::Paused { .. } => None,
            }
        };
        if let Some(code) = rejected {
            // Another Resume is still being delivered: this one may yet coincide with it.
            let outcome = if code == ControlReason::RequestInFlight {
                ControlOutcome::Uncertain
            } else {
                ControlOutcome::Rejected
            };
            self.reply(call, outcome, None, Some(code));
            return;
        }
        if let Pause::Paused { resuming, .. } = &mut self.pause {
            *resuming = true;
        }
        let message = message.filter(|text| !text.trim().is_empty());
        // Messages held while paused run first; the Resume message queues behind them.
        let (purpose, input) = match self.held.pop_front() {
            Some(first) => {
                let appended = message.map(|text| self.held.push_back(text)).is_some();
                let popped = Some(first.clone());
                (
                    Purpose::Resume {
                        call,
                        popped,
                        appended,
                    },
                    first,
                )
            }
            None => (
                Purpose::Resume {
                    call,
                    popped: None,
                    appended: false,
                },
                message.unwrap_or_else(|| CONTINUE_TEXT.to_owned()),
            ),
        };
        self.begin_turn(purpose, input);
    }

    pub(super) fn on_append(
        &mut self,
        call: Call,
        message: Option<String>,
        delivery: Option<AppendDelivery>,
    ) {
        let steer = delivery == Some(AppendDelivery::Steer);
        let Some(text) = message.filter(|text| !text.trim().is_empty()) else {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                None,
                Some(ControlReason::NotSupported),
            );
            return;
        };
        if steer && !self.profile.capabilities.steer {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                None,
                Some(ControlReason::NotSupported),
            );
            return;
        }
        if self.closing {
            self.reply(
                call,
                ControlOutcome::Rejected,
                None,
                Some(ControlReason::Closing),
            );
            return;
        }
        let blocked = match self.pause {
            Pause::Paused { .. } => Some(ControlReason::NoActiveTurn),
            Pause::Pending { .. } => Some(ControlReason::PausePending),
            Pause::None if !self.turn_active || (steer && !self.turn_ready) => {
                Some(ControlReason::NoActiveTurn)
            }
            Pause::None => None,
        };
        if let Some(code) = blocked {
            if steer {
                self.reply(call, ControlOutcome::Rejected, None, Some(code));
            } else {
                // Held for Resume or the next turn; never delivered while paused.
                self.hold(call, text);
                self.advance();
            }
            return;
        }
        if steer {
            self.issue(Purpose::Steer { call }, Command::Steer(text));
        } else if self.profile.native_follow_up {
            let purpose = Purpose::FollowUp {
                call,
                text: text.clone(),
            };
            self.issue(purpose, Command::FollowUp(text));
        } else {
            self.hold(call, text);
        }
    }
}
