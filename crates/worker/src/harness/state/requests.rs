//! Per-execution request registration, correlation and native operation bookkeeping.

use protocol::{
    ControlAnswer, ControlOperation, ControlOutcome, ControlReason, TaskControlPayload,
};

use super::{
    is_recent_steer_correlation, Action, Call, Command, Correlation, InFlight, Machine, Purpose,
};

impl Machine {
    /// Apply one control request. Its answer is an [`Action::Reply`] for `call`, now or once
    /// the native outcome is observed.
    pub fn control(&mut self, call: Call, request: &TaskControlPayload) -> Vec<Action> {
        if let Some(answer) = self
            .recent
            .reserve(request, self.open_round, self.next_round)
        {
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
        self.prune_timed_out_steers();
        self.out.push(Action::Native { op, command });
    }

    /// Retain only recent timed-out Steer correlations and pending Steers. An operation
    /// outside the codec correlation window can no longer be resolved and must not block
    /// settlement.
    pub(super) fn prune_timed_out_steers(&mut self) {
        let newest = self.next_op;
        self.inflight.retain(|op, flight| {
            !(flight.timed_out
                && matches!(flight.purpose, Purpose::Steer { .. })
                && !is_recent_steer_correlation(*op, newest))
        });
        self.pending_steers
            .retain(|op| is_recent_steer_correlation(*op, newest));
    }

    /// Drop every expired Steer correlation once its Round has settled.
    pub(super) fn discard_timed_out_steers(&mut self) {
        self.inflight.retain(|_, flight| {
            !(flight.timed_out && matches!(flight.purpose, Purpose::Steer { .. }))
        });
    }
}
