//! The pure per-execution control state machine (`harness-integration.md#interactive-execution`).
//!
//! Every input (a control request, a decoded native record, a write result, a timer, the
//! execution exit) is applied in one serialized place and answers with [`Action`]s for the
//! driver to perform. Nothing here does I/O or reads a clock, so control acceptance,
//! settlement and closing are ordered exactly as they are fed in. The wait-expiry timer is
//! the runtime's; this machine only refuses a Resume at or after the deadline.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use myrlet_protocol::{
    AppendDelivery, ControlAnswer, ControlOperation, ControlOutcome, ControlReason,
    ExecutionCondition, ExecutionControlState, TaskControlPayload, NATIVE_CONTROL_BOUND_MS,
};

use super::recent::{Fingerprint, Recent, Registered};

/// Bound for one native command response.
pub const RESPONSE_BOUND: Duration = Duration::from_secs(5);
/// Bound from sending a Pause to observing the interrupted turn's settlement.
pub const PAUSE_CONFIRM_BOUND: Duration = Duration::from_secs(8);
/// Grace for the group to exit after stdin closes on settlement.
pub const CLOSE_GRACE: Duration = Duration::from_secs(10);
/// Re-check of a settled Pi run that still reports natively queued messages.
pub const SETTLE_RECHECK: Duration = Duration::from_secs(2);
/// Accepted messages the Worker holds for a later turn.
pub const MAX_HELD_MESSAGES: usize = 32;
/// Input of a Resume without held or supplied messages.
pub const CONTINUE_TEXT: &str = "Continue the Task from where you stopped.";

const _: () = assert!(RESPONSE_BOUND.as_millis() < NATIVE_CONTROL_BOUND_MS as u128);
const _: () = assert!(PAUSE_CONFIRM_BOUND.as_millis() < NATIVE_CONTROL_BOUND_MS as u128);

mod types;

pub use types::{Action, Call, Command, Native, NativeReply, Op, Profile, Timer, Written};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    Startup,
    Next,
    Resume {
        call: Call,
        /// The held message this Resume removed to send first; restored on rejection.
        popped: Option<String>,
        /// The exact held entry this Resume appended for delivery after it; removed by
        /// identity on rejection or write failure so a later Follow-up is never touched.
        appended: Option<u64>,
    },
    Steer {
        call: Call,
    },
    FollowUp {
        call: Call,
        text: String,
    },
    ClearForPause,
    ClearForRecovery,
    Interrupt,
}

impl Purpose {
    /// Whether settlement must wait for this operation's answer before closing.
    fn may_add_work(&self) -> bool {
        !matches!(self, Self::Interrupt | Self::Startup | Self::Next)
    }
}

#[derive(Debug)]
struct InFlight {
    purpose: Purpose,
    /// Answered `uncertain` on timeout; a late response still updates the state.
    timed_out: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pause {
    None,
    Pending {
        gen: u64,
        deadline_ms: i64,
        call: Option<Call>,
        interrupt_sent: bool,
    },
    Paused {
        deadline_ms: i64,
        resuming: bool,
    },
}

/// One execution's serialized control state.
#[derive(Debug)]
pub struct Machine {
    profile: Profile,
    started: bool,
    turn_active: bool,
    turn_ready: bool,
    pause: Pause,
    held: VecDeque<Held>,
    native_queued: u32,
    closing: bool,
    ended: bool,
    inflight: HashMap<Op, InFlight>,
    next_op: Op,
    /// Monotonic identity of held entries, so a rollback removes exactly its own entry.
    next_held: u64,
    pause_gen: u64,
    /// Outstanding calls and the request ID each answers.
    calls: HashMap<Call, String>,
    recent: Recent,
    now_ms: i64,
    out: Vec<Action>,
}

mod control;
mod handlers;
mod turns;

/// One message held by the Worker for a later turn. The identity is internal to the
/// machine: it lets a Resume roll back only the entry it inserted, even when later
/// follow-ups were accepted while its native response was still in flight.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Held {
    id: u64,
    text: String,
}

impl Machine {
    pub fn new(profile: Profile) -> Self {
        Self {
            profile,
            started: false,
            turn_active: false,
            turn_ready: false,
            pause: Pause::None,
            held: VecDeque::new(),
            native_queued: 0,
            closing: false,
            ended: false,
            inflight: HashMap::new(),
            next_op: 0,
            next_held: 0,
            pause_gen: 0,
            calls: HashMap::new(),
            recent: Recent::default(),
            now_ms: 0,
            out: Vec::new(),
        }
    }

    /// Deliver the startup prompt exactly once.
    pub fn start(&mut self, prompt: String) -> Vec<Action> {
        if !self.started && !self.ended {
            self.started = true;
            self.begin_turn(Purpose::Startup, prompt);
        }
        self.take()
    }

    /// The live condition reported with every answer.
    pub fn state(&self) -> ExecutionControlState {
        let (condition, deadline) = match self.pause {
            _ if self.closing => (ExecutionCondition::Closing, None),
            Pause::None => (ExecutionCondition::Running, None),
            Pause::Pending { deadline_ms, .. } => (ExecutionCondition::Pausing, Some(deadline_ms)),
            Pause::Paused { deadline_ms, .. } => (ExecutionCondition::Paused, Some(deadline_ms)),
        };
        ExecutionControlState {
            capabilities: self.profile.capabilities,
            condition,
            turn_active: self.turn_active,
            wait_deadline_ms: deadline,
            wait_remaining_ms: deadline.map(|at| at.saturating_sub(self.now_ms).max(0)),
            queued_messages: self.native_queued,
            held_messages: u32::try_from(self.held.len()).unwrap_or(u32::MAX),
        }
    }

    /// Apply one control request. Its answer is an [`Action::Reply`] for `call`, now or once
    /// the native outcome is observed.
    pub fn control(
        &mut self,
        call: Call,
        request: &TaskControlPayload,
        now_ms: i64,
    ) -> Vec<Action> {
        self.now_ms = now_ms;
        if request.operation == ControlOperation::Status {
            let answer = self.answer(ControlOutcome::Accepted, None, None);
            self.out.push(Action::Reply { call, answer });
            return self.take();
        }
        // An Append without a delivery is a follow-up, so both spellings are one request.
        let delivery = match request.operation {
            ControlOperation::Append => request.delivery.or(Some(AppendDelivery::FollowUp)),
            _ => request.delivery,
        };
        let fingerprint = Fingerprint {
            operation: request.operation,
            message: request.message.clone(),
            delivery,
        };
        // Registered before any native write, so a repeat can never apply twice.
        let early = match self.recent.register(&request.request_id, fingerprint) {
            Registered::Fresh => None,
            // The recorded outcome with the live state of now: a replay must never carry a
            // wait (or its absence) that has since changed.
            Registered::Answered(answer) => Some(ControlAnswer {
                state: Some(self.state()),
                ..answer
            }),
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
        let message = request.message.clone();
        match request.operation {
            ControlOperation::Pause => self.on_pause(call),
            ControlOperation::Resume => self.on_resume(call, message),
            ControlOperation::Append => self.on_append(call, message, request.delivery),
            ControlOperation::Status => {}
        }
        self.take()
    }

    /// Apply one decoded native observation.
    pub fn native(&mut self, event: Native, now_ms: i64) -> Vec<Action> {
        self.now_ms = now_ms;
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
    pub fn written(&mut self, op: Op, result: Written, now_ms: i64) -> Vec<Action> {
        self.now_ms = now_ms;
        if !self.ended {
            self.on_written(op, result);
        }
        self.take()
    }

    pub fn timer(&mut self, timer: Timer, now_ms: i64) -> Vec<Action> {
        self.now_ms = now_ms;
        if !self.ended {
            self.on_timer(timer);
        }
        self.take()
    }

    /// The execution is stopping: settle every outstanding answer honestly.
    pub fn exited(&mut self, now_ms: i64) -> Vec<Action> {
        if self.ended {
            return Vec::new();
        }
        self.now_ms = now_ms;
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
        if let Pause::Pending {
            call: Some(call), ..
        } = self.pause
        {
            self.reply(
                call,
                ControlOutcome::Uncertain,
                None,
                Some(ControlReason::InterruptUnconfirmed),
            );
        }
        self.pause = Pause::None;
        // A Resume or Append still waiting for its native answer may or may not have landed.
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
            state: Some(self.state()),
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

    /// Hold a message at the back and return its identity.
    fn push_held_back(&mut self, text: String) -> u64 {
        self.next_held += 1;
        let id = self.next_held;
        self.held.push_back(Held { id, text });
        id
    }

    /// Hold a message at the front (a withdrawn or restored earlier message).
    fn push_held_front(&mut self, text: String) {
        self.next_held += 1;
        let id = self.next_held;
        self.held.push_front(Held { id, text });
    }

    /// Remove the next message to run.
    fn take_held_front(&mut self) -> Option<String> {
        self.held.pop_front().map(|held| held.text)
    }

    /// Remove exactly the entry `id`, leaving every later accepted message in place.
    fn remove_held(&mut self, id: u64) {
        if let Some(index) = self.held.iter().position(|held| held.id == id) {
            self.held.remove(index);
        }
    }
}

#[cfg(test)]
mod tests;
