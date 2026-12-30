//! Harness-specific behavior in one place.
//!
//! The shared execution machinery — process lifecycle, Task submission and cancellation,
//! the native control/settlement state machine, and Activity sequencing — lives in
//! `adapter/` and `activity/`. Everything that differs between Claude Code, Codex, and Pi
//! lives under this module, reached through one [`Harness`] value per kind:
//!
//! ```text
//! Worker Runtime -> ExecutorAdapter -> HarnessCliAdapter -> Harness (this module)
//!                                                           |- claude
//!                                                           |- codex
//!                                                           `- pi
//! ```
//!
//! [`HarnessKind::for_kind`] is the one place that decides whether an Executor kind is a
//! native interactive Harness; a plain `process` Executor has none. Adding a Harness means
//! adding one module here that constructs a [`Harness`], its [`HarnessKind`] variant, and a
//! variant in each small closed dispatch enum it plugs into ([`codec::Codec`],
//! [`crate::activity::Inner`]). Shared execution and reporting code does not change, and no
//! provider branches spread into unrelated Worker components.

use protocol::ExecutorKind;

pub(crate) mod acp;
pub(crate) mod claude;
pub(crate) mod codec;
pub(crate) mod codex;
pub(crate) mod control;
pub(crate) mod driver;
pub(crate) mod follow;
pub(crate) mod open;
pub(crate) mod pi;
pub(crate) mod recent;
pub(crate) mod recover;
pub(crate) mod state;

pub use codec::RecoveryCheckpoint;

/// One Worker-observed lifecycle transition handed from the driver to the runtime.
///
/// The driver emits interactive `Starting`, `Begin`, `Closing`, `Rejected`, and `Settle`
/// transitions in serialized order; it never emits `Finish`, which the runtime reports only
/// after the process group is proven gone. At `Begin` and `Settle` the driver also publishes
/// the exact observed `events.jsonl` boundary offset to the immutable Activity collector
/// before handing over the signal, so provenance is one-way and never waits on Activity.
/// `persisted` resolves once the runtime has durably recorded the event; the driver waits on
/// it boundedly before answering the caller.
#[derive(Debug)]
pub struct RoundSignal {
    pub event: protocol::LifecycleEvent,
    pub observed_at_ms: i64,
    /// Exact `events.jsonl` offset the driver observed for this transition: before the
    /// proving record for `Begin`, and after the draining record for `Settle`. Persisted
    /// independently with the durable lifecycle observation for recovery.
    pub end_offset: u64,
    /// Compact native-codec state at a Begin/Settle boundary for direct restart recovery.
    /// Absent when the signal is synthesized without an available live codec.
    pub checkpoint: Option<RecoveryCheckpoint>,
    /// Native Round Result text and Usage observed for a Settle. Independent of Activity.
    pub facts: Option<RoundFacts>,
    pub persisted: tokio::sync::oneshot::Sender<()>,
}

/// Text and Usage captured from the native execution record for one Round.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoundFacts {
    pub text: Option<String>,
    pub usage: Option<protocol::Usage>,
}

/// The Harness families with a native headless bidirectional interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessKind {
    Claude,
    Codex,
    Pi,
    Acp,
}

impl HarnessKind {
    /// The Harness family for a configured kind, or `None` for plain `process`: the one
    /// decision whether an Executor has a native interactive interface and Activity.
    pub fn for_kind(kind: ExecutorKind) -> Option<Self> {
        match kind {
            ExecutorKind::Claude => Some(Self::Claude),
            ExecutorKind::Codex => Some(Self::Codex),
            ExecutorKind::Pi => Some(Self::Pi),
            ExecutorKind::Acp => Some(Self::Acp),
            ExecutorKind::Process => None,
        }
    }

    /// Adapter kind for this family; the inverse of [`Self::for_kind`].
    pub fn executor_kind(self) -> ExecutorKind {
        match self {
            Self::Claude => ExecutorKind::Claude,
            Self::Codex => ExecutorKind::Codex,
            Self::Pi => ExecutorKind::Pi,
            Self::Acp => ExecutorKind::Acp,
        }
    }

    /// Executable name resolved from `PATH`; the operator owns installing it.
    pub fn program(self) -> &'static str {
        self.executor_kind().as_str()
    }

    /// The one place that maps a kind to its implementation.
    pub fn harness(self) -> Harness {
        match self {
            Self::Claude => claude::harness(),
            Self::Codex => codex::harness(),
            Self::Pi => pi::harness(),
            Self::Acp => acp::harness(),
        }
    }
}

/// Everything one Harness family owns.
#[derive(Debug, Clone, Copy)]
pub struct Harness {
    /// The documented headless bidirectional invocation.
    pub launch: &'static Launch,
    /// Append behavior verified against this Harness.
    pub profile: state::Profile,
    /// Native stream codec. Activity parsing is not part of native execution.
    pub codec: fn() -> codec::Codec,
}

/// Launch arguments for one Harness.
#[derive(Debug, Clone, Copy)]
pub struct Launch {
    /// Fixed arguments of the headless bidirectional invocation.
    pub args: &'static [&'static str],
    /// Where a `preferredModel` is passed: as a CLI flag, or on the native thread request.
    pub model: ModelArg,
    /// The Harness-native exchange before the startup prompt.
    pub handshake: Handshake,
}

/// How a requested model reaches the Harness.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelArg {
    /// `--model <value>` appended to the CLI arguments (Claude Code, Pi).
    Cli,
    /// Passed on the native session-open request instead (Codex `thread/start`).
    SessionOpen,
}

/// What a Harness needs before it accepts the startup prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handshake {
    /// The startup prompt is the first native record (Claude Code).
    None,
    /// JSON-RPC `initialize` → `initialized` → `thread/start` (Codex App Server).
    AppServer,
    /// One `get_state` query whose reply names the native Session and model (Pi).
    QueryState,
    /// ACP `initialize` → `session/new` (and `session/set_model` when a model is requested).
    Acp,
}

/// Resolve `kind`'s fixed launch arguments, with the requested model where it takes one.
pub fn launch_args(kind: HarnessKind, model: Option<&str>) -> Vec<String> {
    launch_args_with(kind, &[], model)
}

/// Resolve `kind`'s launch arguments. ACP takes the operator-configured `args` from
/// `worker.yaml`; every other Harness keeps its fixed documented invocation.
pub fn launch_args_with(
    kind: HarnessKind,
    configured: &[String],
    model: Option<&str>,
) -> Vec<String> {
    if kind == HarnessKind::Acp {
        return configured.to_vec();
    }
    let harness = kind.harness();
    let mut args: Vec<String> = harness
        .launch
        .args
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
    if let (ModelArg::Cli, Some(model)) = (harness.launch.model, model) {
        args.push("--model".to_owned());
        args.push(model.to_owned());
    }
    args
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn executor_and_harness_kinds_map_both_ways() {
        for kind in [
            HarnessKind::Claude,
            HarnessKind::Codex,
            HarnessKind::Pi,
            HarnessKind::Acp,
        ] {
            assert_eq!(HarnessKind::for_kind(kind.executor_kind()), Some(kind));
        }
        assert_eq!(HarnessKind::for_kind(ExecutorKind::Process), None);
    }

    #[test]
    fn launch_arguments_come_from_the_harness_module() {
        let claude = launch_args(HarnessKind::Claude, None);
        assert_eq!(
            claude,
            vec![
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--dangerously-skip-permissions",
                "--replay-user-messages",
            ]
        );
        assert_eq!(launch_args(HarnessKind::Codex, None), vec!["app-server"]);
        assert_eq!(launch_args(HarnessKind::Pi, None), vec!["--mode", "rpc"]);
    }

    #[test]
    fn the_model_reaches_only_the_cli_harnesses_and_passes_unchanged() {
        let claude = launch_args(HarnessKind::Claude, Some("m-1"));
        assert_eq!(&claude[claude.len() - 2..], ["--model", "m-1"]);
        let pi = launch_args(HarnessKind::Pi, Some("m-1"));
        assert_eq!(pi, vec!["--mode", "rpc", "--model", "m-1"]);
        // Codex takes the model on the native thread request, never on argv.
        assert_eq!(
            launch_args(HarnessKind::Codex, Some("m-1")),
            vec!["app-server"]
        );
        for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
            for forbidden in [
                "--resume",
                "-r",
                "--session",
                "--session-dir",
                "--session-id",
                "--fork",
                "-c",
            ] {
                assert!(
                    !launch_args(kind, None).iter().any(|arg| arg == forbidden),
                    "{kind:?}: {forbidden}"
                );
            }
        }
    }

    #[test]
    fn profiles_follow_the_steer_and_interrupt_capability_matrix() {
        let claude = HarnessKind::Claude.harness().profile;
        assert!(claude.capability_gated && claude.steer_fallback_next_turn);
        assert!(claude.native_steer && claude.native_interrupt);
        assert!(claude.interrupt_receipt_required);
        let codex = HarnessKind::Codex.harness().profile;
        assert!(codex.native_steer && codex.turn_id_required && codex.native_interrupt);
        assert!(!codex.interrupt_receipt_required);
        assert!(!codex.steer_fallback_next_turn && !codex.withdraw_queued_before_interrupt);
        let pi = HarnessKind::Pi.harness().profile;
        assert!(pi.native_steer && !pi.turn_id_required && pi.native_interrupt);
        assert!(!pi.interrupt_receipt_required);
        assert!(pi.withdraw_queued_before_interrupt && !pi.steer_fallback_next_turn);
    }
}
