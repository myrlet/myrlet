//! The protocol-neutral inputs and outputs of the control state machine.

use std::time::Duration;

use protocol::{ControlAnswer, LifecycleEvent, Usage};

/// A native operation issued by the machine.
pub type Op = u64;
/// One control request awaiting its answer.
pub type Call = u64;

/// The exact byte interval a native record occupied in `events.jsonl`.
///
/// A Round begins before the first record that proves actual work and settles after the record
/// that drains it, so a boundary is pinned to observed bytes and never to a re-serialized size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: u64,
    pub end: u64,
}

/// A protocol-neutral native command; each Harness codec frames it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Start a turn with this user input.
    Prompt(String),
    /// Hand a message to the Harness as its native follow-up.
    FollowUp(String),
    /// Ask the Harness to stop the active turn while preserving the Session.
    Interrupt,
    /// Withdraw the Harness's pending native queue (Pi) before an Interrupt.
    ClearQueue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    Response(Op),
    /// A prompt response timed out with no native evidence; see `RECONCILE_BOUND`.
    Reconcile(Op),
    CloseGrace,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Native {
        op: Op,
        command: Command,
    },
    CloseStdin,
    /// Terminate the owned execution through the runner's cancel path.
    Terminate,
    Reply {
        call: Call,
        answer: ControlAnswer,
    },
    Arm {
        timer: Timer,
        after: Duration,
    },
    /// One Worker-observed lifecycle transition, with the exact `events.jsonl` byte offset
    /// the driver pinned it to. The driver never emits `Finish`.
    Lifecycle {
        event: LifecycleEvent,
        end_offset: u64,
    },
    /// Native Round Result text and Usage captured for the open Round. Not a lifecycle event.
    RoundFacts {
        text: Option<String>,
        usage: Option<Usage>,
    },
}

/// A decoded native observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Native {
    Response {
        op: Op,
        result: Result<NativeReply, String>,
    },
    /// A native record proves actual work without changing turn state (an assistant message).
    /// It opens the Round before that record's work is attributed.
    Observed,
    /// Assistant text or token usage observed from the native record. It does not open or
    /// settle a Round; the runtime reports it separately from lifecycle.
    Note {
        text: Option<String>,
        usage: Option<Usage>,
    },
    /// A native turn is running (and, for Codex, its turn id is known).
    TurnStarted,
    /// The turn settled: Pi `agent_settled`, Claude `result`, Codex `turn/completed`.
    /// `interrupted` is true only when native evidence proves an explicit interruption.
    Settled { interrupted: bool },
    /// Pi's complete native queue length changed.
    QueueChanged(u32),
}

/// What a successful response carried.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeReply {
    /// Pi `disposition: handled`: no run started.
    pub handled: bool,
}

/// The result of writing one command to the native stdin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    Ok,
    Failed,
    /// The codec has no active native turn to address (Codex turn id unknown).
    NoActiveTurn,
}

/// The per-Harness behavior the machine needs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Profile {
    /// Prompts receive a native response (Pi, Codex); Claude user messages do not.
    pub acks_prompt: bool,
    /// Follow-ups go natively while a turn is active (Pi).
    pub native_follow_up: bool,
    /// Interrupt and turn-scoped commands need the native turn id (Codex).
    pub turn_id_required: bool,
    /// A verified, session-preserving native interruption path exists.
    pub native_interrupt: bool,
}

/// How one control answer correlates with a Round.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Correlation {
    /// The running Round, or the anticipated next one.
    pub round_number: Option<u32>,
    /// `true` when the answer names an anticipated Round whose exact `request_id` must start.
    pub starts_round: bool,
}
