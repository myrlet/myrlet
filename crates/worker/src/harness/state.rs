//! The pure per-execution control state machine (`harness-integration.md#interactive-execution`).
//!
//! Every input (a control request, a decoded native record, a write result, a timer, the
//! execution exit) is applied in one serialized place and answers with [`Action`]s for the
//! driver to perform. Nothing here does I/O or reads a clock, so append acceptance,
//! interruption, settlement and closing are ordered exactly as they are fed in.
//!
//! Rounds open only on actual native execution evidence, never on accepting a prompt or
//! handing one to the Harness (and never on Claude's pipe write). A settlement that is itself
//! the first evidence still opens — and immediately settles — its Round, so an interrupted
//! turn leaves no invented boundary.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use protocol::{CompletionPolicy, NATIVE_CONTROL_BOUND_MS};

use super::recent::{Recent, RECENT_REQUESTS};

/// Bound for one native command response.
pub const RESPONSE_BOUND: Duration = Duration::from_secs(5);
/// Dedicated bound for a staged ACP `session/load` response before the actual prompt is
/// written. Loading a saved session can replay history and regularly takes longer than an
/// ordinary prompt ACK, so it gets its own bound while staying below the native control
/// bound so the idle Append answer still reaches the caller in time.
pub const STAGED_LOAD_BOUND: Duration = Duration::from_secs(8);
/// Reconciliation bound for a prompt whose native state was never established: no ACK, no
/// turn-start record and no settlement. Once it elapses the execution is ended through the
/// ordinary close path instead of being held as Running/Closing forever when the Task has no
/// whole-execution timeout. It is deliberately far above any observed native start latency and
/// applies only to unresolved control state, never to a turn native evidence established.
pub const RECONCILE_BOUND: Duration = Duration::from_secs(60);
/// Grace for the group to exit after stdin closes on settlement.
pub const CLOSE_GRACE: Duration = Duration::from_secs(10);
/// Bound for native Steer correlations retained after their response window expires.
pub(crate) const STEER_CORRELATION_WINDOW: u64 = RECENT_REQUESTS as u64;
const _: () = assert!(RESPONSE_BOUND.as_millis() < NATIVE_CONTROL_BOUND_MS as u128);
const _: () = assert!(STAGED_LOAD_BOUND.as_millis() < NATIVE_CONTROL_BOUND_MS as u128);

mod control;
mod handlers;
mod requests;
mod rounds;
mod settlement;
mod timers;
mod turns;
mod types;

pub use types::{
    Action, Call, Command, Correlation, Native, NativeReply, Op, Profile, Span, Timer, Written,
};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Purpose {
    /// No control request awaits the startup prompt.
    Prompt,
    /// An Append from settled manual idle that starts the next native turn. Its control
    /// request is answered from the native prompt outcome.
    IdleAppend {
        call: Call,
        request_id: String,
    },
    Steer {
        call: Call,
    },
    /// A native session-preserving interrupt awaiting the resolved terminal observation.
    Interrupt {
        call: Call,
    },
    /// Pi queue withdrawal issued before the native abort of an Interrupt.
    WithdrawQueue {
        call: Call,
    },
    /// Tracked withdrawal of Pi's stale native queue after a Steer missed its ended turn.
    CleanupQueue,
}

impl Purpose {
    /// Whether settlement must wait for this operation's answer before closing.
    fn may_add_work(&self) -> bool {
        matches!(self, Self::Steer { .. } | Self::CleanupQueue)
    }
}

#[derive(Debug)]
struct InFlight {
    purpose: Purpose,
    /// Answered `uncertain` on timeout; a late response still updates the state.
    timed_out: bool,
    /// Native consumption evidence arrived before this operation's acceptance response.
    consumed: bool,
    /// Awaiting a staged write's response before the actual prompt frame is written.
    staged: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RuntimeCapabilities {
    steer: bool,
    interrupt: bool,
}

/// What one outstanding call answers, and how its answer correlates with a Round.
#[derive(Debug)]
pub(super) struct PendingAnswer {
    pub(super) request_id: String,
    pub(super) correlation: Correlation,
}

/// One execution's serialized control state.
#[derive(Debug)]
pub struct Machine {
    profile: Profile,
    /// Capabilities advertised by the live Harness (Claude `system/init`).
    runtime_capabilities: Option<RuntimeCapabilities>,
    /// The immutable Task completion policy captured at claim time.
    completion_policy: CompletionPolicy,
    started: bool,
    turn_active: bool,
    turn_ready: bool,
    /// The prompt whose write optimistically started the active turn and which no native
    /// turn-start record or settlement has reconciled yet. A late response may only release
    /// the turn it still owns; it never touches a newer turn's state.
    optimistic_prompt: Option<Op>,
    native_queued: u32,
    /// A graceful Close was accepted; no new native closing may start until accepted work
    /// has drained, and every later Append is rejected.
    close_requested: bool,
    closing: bool,
    ended: bool,
    /// The native control channel is unusable (stdin loss or a failed reply). The execution
    /// never becomes usable idle again; it converges through the ordinary close path.
    control_lost: bool,
    /// An explicit native Interrupt was requested by `call`; it is awaiting native
    /// interruption evidence. The accepted answer is released only after the Round settles
    /// with reason `interrupted` and the durable settlement is confirmed.
    pending_interrupt: Option<Call>,
    /// A validated native interrupt receipt has been observed for the pending Interrupt.
    interrupt_receipt_confirmed: bool,
    /// A native `aborted*` terminal event was observed for the pending Interrupt.
    interrupt_aborted_observed: bool,
    /// The last settled Round ended `interrupted` and no later Round has opened yet. An
    /// Auto Task in this state stays live idle until an explicit Append, Close, Cancel, or
    /// termination condition; ordinary Auto settlement-to-Close does not apply.
    interrupted_idle: bool,
    inflight: HashMap<Op, InFlight>,
    /// Accepted native steers that have not yet been observed consumed or cancelled.
    pending_steers: HashSet<Op>,
    /// Explicitly tracked child agents still active in this open Round.
    active_children: usize,
    next_op: Op,
    /// Outstanding calls and what each answers.
    calls: HashMap<Call, PendingAnswer>,
    recent: Recent,
    out: Vec<Action>,
    /// The exact byte interval of the native record currently being applied.
    span: Span,
    /// The one open Round; at most one exists per Task.
    open_round: Option<u32>,
    /// The Task-local number the next Round will take; Rounds start at 1.
    next_round: u32,
    /// The accepted idle input that anticipates the next Round and has not begun one yet.
    pending_idle_request: Option<String>,
    /// The operation whose idle input anticipates that Round, so a stale no-run for an older
    /// op can never reject a newer anticipated Round.
    pending_idle_op: Option<Op>,
    /// Whether the one Closing transition has been published.
    closing_announced: bool,
    /// Latest complete assistant text observed for the open Round.
    captured_text: Option<String>,
    /// Usage accumulated for the open Round from native records.
    captured_usage: protocol::Usage,
}

impl Machine {
    pub fn new(profile: Profile, completion_policy: CompletionPolicy) -> Self {
        Self {
            profile,
            runtime_capabilities: None,
            completion_policy,
            started: false,
            turn_active: false,
            turn_ready: false,
            optimistic_prompt: None,
            native_queued: 0,
            close_requested: false,
            closing: false,
            ended: false,
            control_lost: false,
            pending_interrupt: None,
            interrupt_receipt_confirmed: false,
            interrupt_aborted_observed: false,
            interrupted_idle: false,
            inflight: HashMap::new(),
            pending_steers: HashSet::new(),
            active_children: 0,
            next_op: 0,
            calls: HashMap::new(),
            recent: Recent::default(),
            out: Vec::new(),
            span: Span { start: 0, end: 0 },
            open_round: None,
            next_round: 1,
            pending_idle_request: None,
            pending_idle_op: None,
            closing_announced: false,
            captured_text: None,
            captured_usage: protocol::Usage::default(),
        }
    }

    /// Record the exact `events.jsonl` interval of the input being applied, so a Round begins
    /// before the first evidence byte and settles after the draining record.
    pub fn observe(&mut self, span: Span) {
        self.span = span;
    }

    /// The open Round, if any (test observation of the serialized boundary).
    #[cfg(test)]
    pub fn open_round(&self) -> Option<u32> {
        self.open_round
    }

    /// Whether the next native record can open a Round and therefore needs a pre-decode
    /// recovery checkpoint at its byte boundary.
    pub(crate) fn expects_round_evidence(&self) -> bool {
        self.open_round.is_none()
            && !self.ended
            && (self.turn_active || self.native_queued > 0)
            && (self.next_round == 1 || self.pending_idle_request.is_some())
    }

    pub(crate) fn recovery_capabilities(&self) -> Option<(bool, bool)> {
        self.runtime_capabilities
            .map(|capabilities| (capabilities.steer, capabilities.interrupt))
    }

    /// Rebuild the serialized machine for a recovered live native execution.
    ///
    /// The durable record is authoritative for the already-observed Round boundary; the
    /// recovered driver replays the native records since that boundary before serving live
    /// control, so this seed only restores the durable facts and protocol capabilities that
    /// may predate the replay window.
    #[allow(clippy::too_many_arguments)]
    pub fn resume(
        profile: Profile,
        completion_policy: CompletionPolicy,
        lifecycle: &crate::task_store::LifecycleQueue,
        open_round: Option<u32>,
        next_round: u32,
        turn_active: bool,
        capabilities: Option<(bool, bool)>,
        next_op: Op,
    ) -> Self {
        let mut machine = Self::new(profile, completion_policy);
        machine.recent = lifecycle.recent.clone();
        let closing_announced = lifecycle.closing_announced;
        machine.started = true;
        machine.closing_announced = closing_announced;
        machine.close_requested = closing_announced;
        machine.open_round = open_round;
        machine.next_round = next_round;
        // The only settled, live Auto turn that stays open for input was interrupted.
        machine.interrupted_idle = completion_policy == CompletionPolicy::Auto
            && !turn_active
            && next_round > 1
            && !closing_announced;
        machine.turn_active = turn_active;
        machine.turn_ready = turn_active;
        machine.runtime_capabilities =
            capabilities.map(|(steer, interrupt)| RuntimeCapabilities { steer, interrupt });
        // Child gates belong only to the open Round, whose evidence will be replayed.
        // Native message IDs also derive from op; don't reuse a pre-crash caller's IDs.
        machine.next_op = next_op;
        machine
    }

    /// Closing may have been checkpointed after the last settlement but before stdin
    /// closed. Resume the ordinary drain without reissuing the control or its report.
    pub fn resume_drain(&mut self) -> Vec<Action> {
        if self.closing_announced {
            self.advance();
        }
        self.take()
    }

    /// Deliver the startup prompt exactly once.
    pub fn start(&mut self, prompt: String) -> Vec<Action> {
        if !self.started && !self.ended {
            self.started = true;
            self.begin_prompt(Purpose::Prompt, prompt);
        }
        self.take()
    }

    /// Apply one decoded native observation.
    pub fn native(&mut self, event: Native) -> Vec<Action> {
        if !self.ended {
            match event {
                Native::Response { op, result } => self.on_response(op, result),
                Native::Capabilities { steer, interrupt } => {
                    self.runtime_capabilities = Some(RuntimeCapabilities { steer, interrupt });
                }
                Native::TurnStarted => self.on_turn_started(),
                Native::RecoveredSteer { op } => {
                    self.pending_steers
                        .retain(|prior| is_recent_steer_correlation(*prior, op));
                    self.pending_steers.insert(op);
                }
                Native::SteerConsumed { op } => self.on_steer_consumed(op),
                Native::SteerCancelled { op } => self.on_steer_cancelled(op),
                Native::Settled { interrupted } => self.on_settled(interrupted),
                Native::Observed => self.on_observation(),
                Native::Note { text, usage } => self.note(text, usage),
                Native::QueueChanged(count) => self.on_queue_changed(count),
                Native::ChildAgentsChanged { active } => self.on_child_agents_changed(active),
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
    /// An open Round is deliberately not settled here: the termination is uncertain, so the
    /// runtime ends it only once the process group is proven gone.
    pub fn control_lost(&mut self) -> Vec<Action> {
        if !self.ended && !self.closing {
            self.control_lost = true;
            self.start_closing();
            self.advance();
        }
        self.take()
    }

    /// The execution is stopping: settle every outstanding answer honestly.
    ///
    /// An open Round is deliberately left open here too: the runtime settles it once the
    /// process group is proven gone, so uncertain termination never manufactures Idle.
    pub fn exited(&mut self) -> Vec<Action> {
        if self.ended {
            return Vec::new();
        }
        self.ended = true;
        self.closing = true;
        self.turn_active = false;
        self.inflight.clear();
        // An Interrupt whose native terminal event was never observed cannot be claimed as
        // accepted; the live execution itself has ended. Answer it as uncertain.
        if let Some(call) = self.pending_interrupt.take() {
            self.reply_delivery_unknown(call);
        }
        // An Append still waiting for its native answer may or may not have landed.
        let calls: Vec<Call> = self.calls.keys().copied().collect();
        for call in calls {
            self.reply_delivery_unknown(call);
        }
        self.take()
    }

    fn take(&mut self) -> Vec<Action> {
        std::mem::take(&mut self.out)
    }

    pub(crate) fn steer_supported(&self) -> bool {
        if self.profile.capability_gated {
            self.runtime_capabilities.is_some_and(|cap| cap.steer)
        } else {
            self.profile.native_steer
        }
    }

    pub(crate) fn interrupt_supported(&self) -> bool {
        if self.profile.capability_gated {
            self.runtime_capabilities.is_some_and(|cap| cap.interrupt)
        } else {
            self.profile.native_interrupt
        }
    }

    /// Whether an explicitly tracked child agent still blocks Round settlement.
    pub(super) fn children_pending(&self) -> bool {
        self.active_children > 0
    }

    /// Whether the driver still holds a usable live native control channel.
    ///
    /// This is the one observation the heartbeat samples for actionable idle: a live,
    /// interactive execution not already draining. It is never a Task status and never
    /// derived from missing events.
    pub fn control_available(&self) -> bool {
        self.started
            && !self.ended
            && !self.closing
            && !self.close_requested
            && !self.control_lost
            && self.pending_interrupt.is_none()
    }
}

/// A correlation for an answer that names the running Round only.
fn running_correlation(round_number: Option<u32>) -> Correlation {
    Correlation {
        round_number,
        starts_round: false,
    }
}

/// A correlation for an accepted idle input: the anticipated next Round starts only for this
/// exact request.
fn anticipated_correlation(round_number: Option<u32>) -> Correlation {
    Correlation {
        round_number,
        starts_round: true,
    }
}

pub(crate) fn is_recent_steer_correlation(op: Op, newest: Op) -> bool {
    newest.saturating_sub(op) < STEER_CORRELATION_WINDOW
}

#[cfg(test)]
mod tests;
