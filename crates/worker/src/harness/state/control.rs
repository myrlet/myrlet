//! Transition rules of [`Machine`] for Append, Interrupt, and Close requests.

use protocol::{ControlOutcome, ControlReason};

use super::{running_correlation, Call, Command, Machine, PendingAnswer, Purpose};

impl Machine {
    pub(super) fn on_append(
        &mut self,
        call: Call,
        request_id: &str,
        text: String,
        after_round: Option<u32>,
    ) {
        self.calls.insert(
            call,
            PendingAnswer {
                request_id: request_id.to_owned(),
                correlation: running_correlation(self.open_round),
            },
        );
        // The Hub rejects a blank message before relaying, so this is a contract guard for
        // a malformed payload rather than an ordinary client path.
        if text.trim().is_empty() {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                Some(ControlReason::NotSupported),
                running_correlation(self.open_round),
            );
            return;
        }
        if self.close_requested || self.closing || self.control_lost {
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::Closing),
                running_correlation(self.open_round),
            );
            return;
        }
        // The optional compare-and-act guard is enforced at this serialized boundary against
        // the actually usable idle or running Round, never against an earlier idle.
        if !self.guard_matches(after_round) {
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::RoundMismatch),
                running_correlation(self.open_round),
            );
            return;
        }
        if !self.turn_active {
            if self.is_usable_idle() && !self.optimistic_prompt_taken() {
                self.start_idle_append(call, request_id, text);
                self.advance();
            } else {
                self.reply(
                    call,
                    ControlOutcome::Rejected,
                    Some(ControlReason::ControlBusy),
                    running_correlation(self.open_round),
                );
            }
            return;
        }
        if self.steer_supported() {
            // Running Append always uses the Harness-native Steer; there is no buffering,
            // replay, or fallback to a later prompt.
            self.issue(Purpose::Steer { call }, Command::Steer(text));
        } else {
            // While a turn runs, a steer stays in the same Round; an unsupported version is
            // rejected without opening a boundary or writing natively.
            self.reply(
                call,
                ControlOutcome::Unsupported,
                Some(ControlReason::NotSupported),
                running_correlation(self.open_round),
            );
        }
    }

    /// An explicit Interrupt asks the current Harness turn to stop while preserving the
    /// live execution, control pipe and native Session.
    ///
    /// The `accepted` answer is released only after an explicit native interrupted terminal
    /// event settles the running Round to `interrupted` and its durable settlement is
    /// confirmed. An already-usable idle execution is an idempotent success without relay.
    /// An adapter without a verified native interruption path answers `unsupported`; no
    /// signal or process cancellation is ever used as a fallback.
    pub(super) fn on_interrupt(&mut self, call: Call, request_id: &str) {
        self.calls.insert(
            call,
            PendingAnswer {
                request_id: request_id.to_owned(),
                correlation: running_correlation(self.open_round),
            },
        );
        if self.ended {
            self.reply(
                call,
                ControlOutcome::Unavailable,
                Some(ControlReason::NoLiveExecution),
                running_correlation(self.open_round),
            );
            return;
        }
        if !self.interrupt_supported() {
            self.reply(
                call,
                ControlOutcome::Unsupported,
                Some(ControlReason::NotSupported),
                running_correlation(self.open_round),
            );
            return;
        }
        if self.close_requested || self.closing || self.control_lost {
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::Closing),
                running_correlation(self.open_round),
            );
            return;
        }
        if self.background_pending() {
            // Background work started in this Round is accepted work and native interrupt
            // does not cancel it; never report a pause success or interrupted Idle while it
            // remains.
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::ControlBusy),
                running_correlation(self.open_round),
            );
            return;
        }
        if self.pending_interrupt.is_some() {
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::ControlBusy),
                running_correlation(self.open_round),
            );
            return;
        }
        // Only a running Round has an active turn to interrupt. An already-idle execution is
        // an idempotent success; a `starting` execution has no established Round yet.
        if self.open_round.is_none() {
            if self.is_usable_idle() {
                self.reply(
                    call,
                    ControlOutcome::Accepted,
                    None,
                    running_correlation(None),
                );
            } else {
                self.reply(
                    call,
                    ControlOutcome::Rejected,
                    Some(ControlReason::NoActiveTurn),
                    running_correlation(None),
                );
            }
            return;
        }
        if !self.turn_active {
            // The Round is open but no turn is active (a settlement is being applied).
            self.reply(
                call,
                ControlOutcome::Rejected,
                Some(ControlReason::NoActiveTurn),
                running_correlation(self.open_round),
            );
            return;
        }
        self.pending_interrupt = Some(call);
        self.interrupt_receipt_confirmed = !self.profile.interrupt_receipt_required;
        self.interrupt_aborted_observed = false;
        // Pi withdraws its pending native queue before the abort; Codex and Claude Code
        // interrupt directly through their native control channels.
        if self.profile.withdraw_queued_before_interrupt {
            self.issue(Purpose::WithdrawQueue { call }, Command::ClearQueue);
        } else {
            self.issue(Purpose::Interrupt { call }, Command::Interrupt);
        }
    }

    /// Latch a graceful Close and stop accepting new Appends.
    ///
    /// The answer acknowledges the request, never Finish, and it names the running Round
    /// because the close itself starts no new work. An idle execution with nothing accepted
    /// begins closing immediately; a running one drains its current turn and any already
    /// accepted follow-ups through the ordinary `advance` path. A repeated Close is
    /// idempotent: it never reopens or interrupts the execution.
    pub(super) fn on_close(&mut self, call: Call, request_id: &str) {
        self.calls.insert(
            call,
            PendingAnswer {
                request_id: request_id.to_owned(),
                correlation: running_correlation(self.open_round),
            },
        );
        if self.ended {
            self.reply(
                call,
                ControlOutcome::Unavailable,
                Some(ControlReason::NoLiveExecution),
                running_correlation(self.open_round),
            );
            return;
        }
        let first = !self.close_requested;
        self.close_requested = true;
        // Publish the serialized transition before waking the caller (#301). A repeated Close
        // is idempotent and publishes no second Closing.
        if first {
            self.announce_closing();
        }
        self.reply(
            call,
            ControlOutcome::Accepted,
            None,
            running_correlation(self.open_round),
        );
        self.advance();
    }
}
