use serde::{Deserialize, Serialize};

use crate::inventory::{ExecutorKind, WorkerInventory};

/// The ten Hub-owned Task states. `finished` is ordinary completion, `failed` is an abnormal
/// termination, and `cancelled` is explicit cancellation; none is a success/failure verdict.
///
/// `draft | held | queued` are the unclaimed lifecycle; `starting | running | idle |
/// closing` are the claimed execution lifecycle, each backed by a serialized Worker
/// lifecycle report; `finished | failed | cancelled` are terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Draft,
    Held,
    Queued,
    Starting,
    Running,
    Idle,
    Closing,
    Finished,
    Failed,
    Cancelled,
}

impl TaskStatus {
    /// `finished`, `failed`, and `cancelled` never change again.
    ///
    /// A `draft` is not terminal: it can be edited, triggered, or cancelled.
    pub fn is_terminal(&self) -> bool {
        matches!(self, Self::Finished | Self::Failed | Self::Cancelled)
    }

    /// Whether this state holds the Task's one claim and Slot: `starting`, `running`,
    /// `idle`, or `closing`.
    pub fn is_claimed(&self) -> bool {
        matches!(
            self,
            Self::Starting | Self::Running | Self::Idle | Self::Closing
        )
    }

    /// Whether Hub may move a Task directly from `self` to `next`.
    ///
    /// Submission moves a Task straight to `queued` when its prerequisites are already
    /// `finished`, and leaves it `held` otherwise. An explicit manual trigger releases a
    /// `draft` to `queued` or `held` by the same readiness rule. A committed claim moves a
    /// `queued` Task to `starting`; the serialized Worker lifecycle then opens a Round
    /// (`running`). A later Round, or Round 1 from a zero-Round `idle` Task with accepted
    /// idle input, begins directly from `idle`. An `idle` settlement returns a Manual Task
    /// to `idle` and moves an Auto Task to `closing`; an `interrupted` settlement returns
    /// either policy to `idle`, while a `terminated` settlement moves a `running` or
    /// `closing` Task to the terminal `failed` state. An edit
    /// that makes a `queued` Task wait on a non-`finished` dependency moves it back to
    /// `held`. A zero-round abnormal termination moves `starting`, `idle`, or `closing` to
    /// `failed`. Cancellation is allowed from every non-terminal state and is never
    /// overwritten. Finish is reachable only from `starting` (no launch happened), `idle`,
    /// or `closing`; a `running` Task must settle its open Round first.
    pub fn can_transition_to(&self, next: TaskStatus) -> bool {
        use TaskStatus::*;
        if next == Cancelled {
            return !self.is_terminal();
        }
        matches!(
            (self, next),
            (Draft, Held)
                | (Draft, Queued)
                | (Held, Queued)
                | (Queued, Held)
                | (Queued, Starting)
                | (Starting, Running)
                | (Starting, Idle)
                | (Starting, Closing)
                | (Starting, Finished)
                | (Starting, Failed)
                | (Running, Idle)
                | (Running, Closing)
                | (Running, Failed)
                | (Idle, Running)
                | (Idle, Closing)
                | (Idle, Finished)
                | (Idle, Failed)
                | (Closing, Failed)
                | (Closing, Finished)
        )
    }
}

wire_tokens! {
    TaskStatus {
        Draft => "draft",
        Held => "held",
        Queued => "queued",
        Starting => "starting",
        Running => "running",
        Idle => "idle",
        Closing => "closing",
        Finished => "finished",
        Failed => "failed",
        Cancelled => "cancelled",
    }
}

/// When a native Harness execution begins closing (`harness-integration.md#interactive-execution`).
///
/// `auto` (the default, including every definition that omits the field) closes on ordinary
/// native settlement. `manual` retains a usable live execution after each settled turn for
/// further Append input until an authorized graceful Close or an existing termination
/// condition. The policy is execution-level definition input; it never becomes a Task status.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CompletionPolicy {
    /// Close when the last native turn settles and no accepted work remains.
    #[default]
    Auto,
    /// Retain the live execution between turns for further input.
    Manual,
}

wire_tokens! {
    CompletionPolicy {
        Auto => "auto",
        Manual => "manual",
    }
}

/// Claim ordering priority (`task-model.md#task-priority`): a `high` Task is claimed before
/// a `normal` (default) one, and `normal` before `low`. Omitted on the wire means `normal`.
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
#[serde(rename_all = "camelCase")]
pub enum TaskPriority {
    Low,
    #[default]
    Normal,
    High,
}

wire_tokens! {
    TaskPriority {
        Low => "low",
        Normal => "normal",
        High => "high",
    }
}

impl TaskPriority {
    /// Numeric rank stored in the `tasks.priority` column for claim ordering.
    pub fn rank(self) -> i64 {
        match self {
            Self::Low => 0,
            Self::Normal => 1,
            Self::High => 2,
        }
    }

    /// The priority for a stored numeric rank; an unknown rank is corrupt storage.
    pub fn from_rank(rank: i64) -> Option<Self> {
        match rank {
            0 => Some(Self::Low),
            1 => Some(Self::Normal),
            2 => Some(Self::High),
            _ => None,
        }
    }

    /// Whether `self` is the omitted/default token, so the wire omits it.
    pub(crate) fn is_normal(&self) -> bool {
        *self == Self::Normal
    }
}

impl CompletionPolicy {
    /// Whether this interactive Executor kind can honor the policy. Manual completion needs
    /// a native bidirectional interface; the plain `process` executor is non-interactive.
    pub fn supports_executor(self, kind: ExecutorKind) -> bool {
        match self {
            Self::Auto => true,
            Self::Manual => matches!(
                kind,
                ExecutorKind::Claude | ExecutorKind::Codex | ExecutorKind::Pi | ExecutorKind::Acp
            ),
        }
    }

    /// The configured Executor kinds of `inventory` that can honor this policy, in order.
    pub fn compatible_kinds(
        self,
        inventory: &WorkerInventory,
    ) -> impl Iterator<Item = ExecutorKind> + '_ {
        inventory
            .executor_kinds()
            .filter(move |kind| self.supports_executor(*kind))
    }

    /// Whether `self` is the omitted/default token, so the wire omits it.
    pub(super) fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

/// Harness cancellation response relayed by a Worker; never a claim of physical termination.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CancelState {
    Confirmed,
    Failed,
    Uncertain,
    Unsupported,
}

wire_tokens! {
    CancelState {
        Confirmed => "confirmed",
        Failed => "failed",
        Uncertain => "uncertain",
        Unsupported => "unsupported",
    }
}
