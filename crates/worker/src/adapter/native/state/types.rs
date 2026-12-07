//! The protocol-neutral inputs and outputs of the control state machine.

use std::time::Duration;

use myrlet_protocol::{ControlAnswer, ControlCapabilities, ControlReason};

/// A native operation issued by the machine.
pub type Op = u64;
/// One control request awaiting its answer.
pub type Call = u64;

/// A protocol-neutral native command; each Harness codec frames it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Start a turn with this user input.
    Prompt(String),
    Steer(String),
    FollowUp(String),
    Interrupt,
    /// Remove natively queued messages and return their texts (Pi).
    ClearQueue,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timer {
    Response(Op),
    PauseConfirm(u64),
    CloseGrace,
    SettleRecheck,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
}

/// A decoded native observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Native {
    Response {
        op: Op,
        result: Result<NativeReply, String>,
    },
    /// A native turn is running (and, for Codex, its turn id is known).
    TurnStarted,
    /// The turn settled: Pi `agent_settled`, Claude `result`, Codex `turn/completed`.
    Settled,
    /// Pi's complete native queue length changed.
    QueueChanged(u32),
}

/// What a successful response carried.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeReply {
    /// Pi `disposition: handled`: no run started.
    pub handled: bool,
    /// Pi `clear_queue` texts, steering first.
    pub cleared: Vec<String>,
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
    pub capabilities: ControlCapabilities,
    /// Prompts receive a native response (Pi, Codex); Claude user messages do not.
    pub acks_prompt: bool,
    /// Follow-ups go natively while a turn is active (Pi); otherwise the Worker holds them.
    pub native_follow_up: bool,
    /// Pause withdraws the native queue before interrupting (Pi).
    pub clear_queue_on_pause: bool,
    /// Interrupt and steer need the native turn id (Codex).
    pub turn_id_required: bool,
    /// Caveat reason on an accepted Pause (Codex `toolsMayContinue`).
    pub pause_caveat: Option<ControlReason>,
}
