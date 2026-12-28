//! Per-execution request registration, correlation and native operation bookkeeping.

use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlPayload,
};

use super::{running_correlation, Action, Call, Command, Correlation, InFlight, Machine, Purpose};
use crate::harness::recent::{Fingerprint, Registered};

impl Machine {
    /// Apply one control request. Its answer is an [`Action::Reply`] for `call`, now or once
    /// the native outcome is observed.
    pub fn control(&mut self, call: Call, request: &TaskControlPayload) -> Vec<Action> {
        // A close or interrupt carries no message; its empty fingerprint can never match an
        // append, so reusing an ID across operations is detected as a reused request.
        let fingerprint = Fingerprint {
            operation: request.operation,
            message: request.message.clone().unwrap_or_default(),
            after_round: request.after_round,
        };
        // Registered before any native write, so a repeat can never apply twice.
        let early = match self.recent.register(&request.request_id, fingerprint) {
            Registered::Fresh => None,
            Registered::Answered(answer) => Some(answer),
            Registered::InFlight => Some(self.answer(
                ControlOutcome::Uncertain,
                Some(ControlReason::RequestInFlight),
                running_correlation(self.open_round),
            )),
            Registered::Reused => Some(self.answer(
                ControlOutcome::Rejected,
                Some(ControlReason::RequestIdReused),
                running_correlation(self.open_round),
            )),
        };
        if let Some(answer) = early {
            self.out.push(Action::Reply { call, answer });
            return self.take();
        }
        match request.operation {
            ControlOperation::Append => {
                self.on_append(
                    call,
                    &request.request_id,
                    request.message.clone().unwrap_or_default(),
                    request.after_round,
                );
            }
            ControlOperation::Interrupt => self.on_interrupt(call, &request.request_id),
            ControlOperation::Close => self.on_close(call, &request.request_id),
        }
        self.take()
    }

    pub(super) fn answer(
        &self,
        outcome: ControlOutcome,
        reason: Option<ControlReason>,
        correlation: Correlation,
    ) -> ControlAnswer {
        ControlAnswer {
            outcome,
            reason,
            round_number: correlation.round_number,
            starts_round: correlation.starts_round,
        }
    }

    /// Answer `call` once and record the answer for a repeated request ID.
    pub(super) fn reply(
        &mut self,
        call: Call,
        outcome: ControlOutcome,
        reason: Option<ControlReason>,
    ) {
        let Some(pending) = self.calls.remove(&call) else {
            return;
        };
        let answer = self.answer(outcome, reason, pending.correlation);
        self.recent.record(&pending.request_id, answer.clone());
        self.out.push(Action::Reply { call, answer });
    }

    pub(super) fn reply_delivery_unknown(&mut self, call: Call) {
        self.reply(
            call,
            ControlOutcome::Uncertain,
            Some(ControlReason::NativeDeliveryUnknown),
        );
    }

    pub(super) fn issue(&mut self, purpose: Purpose, command: Command) {
        self.next_op += 1;
        let op = self.next_op;
        self.inflight.insert(
            op,
            InFlight {
                purpose,
                timed_out: false,
                consumed: false,
                staged: false,
            },
        );
        self.out.push(Action::Native { op, command });
    }
}
