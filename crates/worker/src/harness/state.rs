//! The pure per-execution control state machine (`harness-integration.md#interactive-execution`).
//!
//! Every input (a control request, a decoded native record, a write result, a timer, the
//! execution exit) is applied in one serialized place and answers with [`Action`]s for the
//! driver to perform. Nothing here does I/O or reads a clock, so append acceptance,
//! settlement and closing are ordered exactly as they are fed in.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use protocol::{
    AppendDelivery, CompletionPolicy, ControlAnswer, ControlOperation, ControlOutcome,
    ControlReason, ExecutionState, TaskControlPayload, NATIVE_CONTROL_BOUND_MS,
};

use super::recent::{Fingerprint, Recent, Registered};

/// Bound for one native command response.
pub const RESPONSE_BOUND: Duration = Duration::from_secs(5);
/// Reconciliation bound for a prompt whose native state was never established: no ACK, no
/// turn-start record and no settlement. Once it elapses the execution is ended through the
/// ordinary close path instead of being held as Running/Closing forever when the Task has no
/// whole-execution timeout. It is deliberately far above any observed native start latency and
/// applies only to unresolved control state, never to a turn native evidence established.
pub const RECONCILE_BOUND: Duration = Duration::from_secs(60);
/// Grace for the group to exit after stdin closes on settlement.
pub const CLOSE_GRACE: Duration = Duration::from_secs(10);
/// Re-check of a settled Pi run that still reports natively queued messages.
pub const SETTLE_RECHECK: Duration = Duration::from_secs(2);
/// Accepted messages the Worker holds for a later turn.
pub const MAX_HELD_MESSAGES: usize = 32;

const _: () = assert!(RESPONSE_BOUND.as_millis() < NATIVE_CONTROL_BOUND_MS as u128);

mod types;

pub use types::{Action, Call, Command, Native, NativeReply, Op, Profile, Timer, Written};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    /// The startup prompt or a Worker-held follow-up; no control request awaits it.
    Prompt,
    /// An Append from settled manual idle that starts the next native turn. Its control
    /// request is answered from the native prompt outcome.
    IdleAppend {
        call: Call,
    },
    Steer {
        call: Call,
    },
    FollowUp {
        call: Call,
        text: String,
    },
    ClearForRecovery,
}

impl Purpose {
    /// Whether settlement must wait for this operation's answer before closing.
    fn may_add_work(&self) -> bool {
        !matches!(self, Self::Prompt | Self::IdleAppend { .. })
    }
}

#[derive(Debug)]
struct InFlight {
    purpose: Purpose,
    /// Answered `uncertain` on timeout; a late response still updates the state.
    timed_out: bool,
}

/// One execution's serialized control state.
#[derive(Debug)]
pub struct Machine {
    profile: Profile,
    /// The immutable Task completion policy captured at claim time.
    completion_policy: CompletionPolicy,
    started: bool,
    turn_active: bool,
    turn_ready: bool,
    /// The prompt whose write optimistically started the active turn and which no native
    /// turn-start record or settlement has reconciled yet. A late response may only release
    /// the turn it still owns; it never touches a newer turn's state.
    optimistic_prompt: Option<Op>,
    held: VecDeque<String>,
    native_queued: u32,
    /// A graceful Close was accepted; no new native closing may start until accepted work
    /// has drained, and every later Append is rejected.
    close_requested: bool,
    closing: bool,
    ended: bool,
    inflight: HashMap<Op, InFlight>,
    next_op: Op,
    /// Outstanding calls and the request ID each answers.
    calls: HashMap<Call, String>,
    recent: Recent,
    out: Vec<Action>,
}

mod control;
mod handlers;
mod turns;

impl Machine {
    pub fn new(profile: Profile, completion_policy: CompletionPolicy) -> Self {
        Self {
            profile,
            completion_policy,
            started: false,
            turn_active: false,
            turn_ready: false,
            optimistic_prompt: None,
            held: VecDeque::new(),
            native_queued: 0,
            close_requested: false,
            closing: false,
            ended: false,
            inflight: HashMap::new(),
            next_op: 0,
            calls: HashMap::new(),
            recent: Recent::default(),
            out: Vec::new(),
        }
    }

    /// Deliver the startup prompt exactly once.
    pub fn start(&mut self, prompt: String) -> Vec<Action> {
        if !self.started && !self.ended {
            self.started = true;
            self.begin_turn(Purpose::Prompt, prompt);
        }
        self.take()
    }

    /// Apply one control request. Its answer is an [`Action::Reply`] for `call`, now or once
    /// the native outcome is observed.
    pub fn control(&mut self, call: Call, request: &TaskControlPayload) -> Vec<Action> {
        // An Append without a delivery is a follow-up.
        let delivery = request.delivery.or(Some(AppendDelivery::FollowUp));
        // A close carries no message or delivery; its empty fingerprint can never match an
        // append, so reusing an ID across operations is detected as a reused request.
        let fingerprint = Fingerprint {
            operation: request.operation,
            message: request.message.clone().unwrap_or_default(),
            delivery,
        };
        // Registered before any native write, so a repeat can never apply twice.
        let early = match self.recent.register(&request.request_id, fingerprint) {
            Registered::Fresh => None,
            Registered::Answered(answer) => Some(answer),
            Registered::InFlight => Some(self.answer(
                ControlOutcome::Uncertain,
                None,
                Some(ControlReason::RequestInFlight),
            )),
            Registered::Reused => Some(self.answer(
                ControlOutcome::Rejected,
                None,
                Some(ControlReason::RequestIdReused),
            )),
        };
        if let Some(answer) = early {
            self.out.push(Action::Reply { call, answer });
            return self.take();
        }
        self.calls.insert(call, request.request_id.clone());
        match request.operation {
            ControlOperation::Append => {
                self.on_append(
                    call,
                    request.message.clone().unwrap_or_default(),
                    request.delivery,
                );
            }
            ControlOperation::Close => self.on_close(call),
        }
        self.take()
    }

    /// Apply one decoded native observation.
    pub fn native(&mut self, event: Native) -> Vec<Action> {
        if !self.ended {
            match event {
                Native::Response { op, result } => self.on_response(op, result),
                Native::TurnStarted => self.on_turn_started(),
                Native::Settled => self.on_settled(),
                Native::QueueChanged(count) => self.native_queued = count,
            }
        }
        self.take()
    }

    /// Apply the result of writing `op`'s command to stdin.
    pub fn written(&mut self, op: Op, result: Written) -> Vec<Action> {
        if !self.ended {
            self.on_written(op, result);
        }
        self.take()
    }

    pub fn timer(&mut self, timer: Timer) -> Vec<Action> {
        if !self.ended {
            self.on_timer(timer);
        }
        self.take()
    }

    /// The native control channel is unusable (a reply or auxiliary write failed, or stdin was
    /// closed outside an owned operation). The execution is not available for input any more:
    /// enter the ordinary bounded close path immediately instead of reporting a usable idle.
    ///
    /// Delivery uncertainty of any outstanding request is preserved; the answer paths treat
    /// it exactly like a failed prompt write.
    pub fn control_lost(&mut self) -> Vec<Action> {
        if !self.ended && !self.closing {
            self.start_closing();
            self.advance();
        }
        self.take()
    }

    /// The execution is stopping: settle every outstanding answer honestly.
    pub fn exited(&mut self) -> Vec<Action> {
        if self.ended {
            return Vec::new();
        }
        self.ended = true;
        self.closing = true;
        self.turn_active = false;
        self.inflight.clear();
        if !self.held.is_empty() {
            tracing::warn!(
                held = self.held.len(),
                "handling ended with Worker-held messages that were never delivered"
            );
        }
        // An Append still waiting for its native answer may or may not have landed.
        let calls: Vec<Call> = self.calls.keys().copied().collect();
        for call in calls {
            self.reply(
                call,
                ControlOutcome::Uncertain,
                None,
                Some(ControlReason::NativeDeliveryUnknown),
            );
        }
        self.take()
    }

    fn take(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.out)
    }

    /// The Worker-observed execution availability, derived only from serialized facts.
    ///
    /// `None` means the execution has not started or has ended, so no observation exists.
    /// A rejected native prompt that never started a turn leaves no active turn and no
    /// pending work, which reads as `idle` exactly as an ordinary settled turn does.
    pub fn execution_state(&self) -> Option<ExecutionState> {
        if self.ended || !self.started {
            return None;
        }
        if self.closing || self.close_requested {
            return Some(ExecutionState::Closing);
        }
        if self.turn_active {
            return Some(ExecutionState::Running);
        }
        let busy = self
            .inflight
            .values()
            .any(|flight| !flight.timed_out && flight.purpose.may_add_work());
        if !self.held.is_empty() || self.native_queued > 0 || busy {
            Some(ExecutionState::Running)
        } else {
            Some(ExecutionState::Idle)
        }
    }

    fn answer(
        &self,
        outcome: ControlOutcome,
        delivery: Option<AppendDelivery>,
        reason: Option<ControlReason>,
    ) -> ControlAnswer {
        ControlAnswer {
            outcome,
            delivery,
            reason,
        }
    }

    /// Answer `call` once and record the answer for a repeated request ID.
    fn reply(
        &mut self,
        call: Call,
        outcome: ControlOutcome,
        delivery: Option<AppendDelivery>,
        reason: Option<ControlReason>,
    ) {
        let Some(request_id) = self.calls.remove(&call) else {
            return;
        };
        let answer = self.answer(outcome, delivery, reason);
        self.recent.record(&request_id, answer.clone());
        self.out.push(Action::Reply { call, answer });
    }

    fn issue(&mut self, purpose: Purpose, command: Command) {
        self.next_op += 1;
        let op = self.next_op;
        self.inflight.insert(
            op,
            InFlight {
                purpose,
                timed_out: false,
            },
        );
        self.out.push(Action::Native { op, command });
    }

    /// The active turn is the one `op`'s prompt optimistically started and no native record
    /// has reconciled: only this prompt may release it.
    fn owns_turn(&self, op: Op) -> bool {
        self.optimistic_prompt == Some(op)
    }

    /// Native evidence (a turn-start record or a settlement) has reconciled the optimistic
    /// turn, so a later response for that prompt no longer owns it.
    fn corroborate_turn(&mut self, op: Op) {
        if self.optimistic_prompt == Some(op) {
            self.optimistic_prompt = None;
        }
    }

    /// Release the optimistic turn only when `op` still owns it; an older response must never
    /// clear the state of a newer turn.
    fn release_owned_turn(&mut self, op: Op) {
        if self.optimistic_prompt == Some(op) {
            self.optimistic_prompt = None;
            self.turn_active = false;
            self.turn_ready = false;
        }
    }
}

#[cfg(test)]
mod tests;
