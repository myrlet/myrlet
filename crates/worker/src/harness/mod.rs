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
//! Adding a Harness means adding one module here that constructs a [`Harness`], plus a
//! variant in each small closed dispatch enum it plugs into ([`codec::Codec`],
//! [`crate::activity::Inner`], and [`Layout`]). Shared execution and reporting code does not
//! change, and no provider branches spread into unrelated Worker components.

use protocol::ExecutorKind;

pub(crate) mod claude;
pub(crate) mod codec;
pub(crate) mod codex;
pub(crate) mod control;
pub(crate) mod driver;
pub(crate) mod follow;
pub(crate) mod open;
pub(crate) mod pi;
pub(crate) mod recent;
pub(crate) mod state;

pub(crate) mod file_stats;

use crate::activity::{Inner, Usage};

pub use crate::activity::ActivityParser;

/// The Harness families with a native headless bidirectional interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessKind {
    Claude,
    Codex,
    Pi,
}

impl HarnessKind {
    /// The Harness family for a configured kind, or `None` for plain `process`.
    pub fn for_kind(kind: ExecutorKind) -> Option<Self> {
        match kind {
            ExecutorKind::Claude => Some(Self::Claude),
            ExecutorKind::Codex => Some(Self::Codex),
            ExecutorKind::Pi => Some(Self::Pi),
            ExecutorKind::Process => None,
        }
    }

    /// Adapter kind for this family.
    pub fn executor_kind(self) -> ExecutorKind {
        match self {
            Self::Claude => ExecutorKind::Claude,
            Self::Codex => ExecutorKind::Codex,
            Self::Pi => ExecutorKind::Pi,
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
        }
    }
}

/// Everything one Harness family owns.
#[derive(Debug, Clone, Copy)]
pub struct Harness {
    pub kind: HarnessKind,
    /// The documented headless bidirectional invocation.
    pub launch: &'static Launch,
    /// Append behavior verified against this Harness.
    pub profile: state::Profile,
    /// Native stream codec and Activity parser constructors.
    pub events: Events,
    /// Native Session storage layout for optional path resolution.
    pub sessions: Sessions,
}

/// Launch arguments for one Harness.
#[derive(Debug, Clone, Copy)]
pub struct Launch {
    /// Fixed arguments of the headless bidirectional invocation.
    pub args: &'static [&'static str],
    /// Where a `preferredModel` is passed: as a CLI flag, or on the native thread request.
    pub model: ModelArg,
    /// Whether the handshake asks for the native Session state before the first prompt.
    pub query_state: bool,
    /// An extra Harness-native handshake before the startup prompt.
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

/// A Session-open handshake a Harness needs before it accepts a prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handshake {
    /// The startup prompt is the first native record (Claude Code, Pi).
    None,
    /// JSON-RPC `initialize` → `initialized` → `thread/start` (Codex App Server).
    AppServer,
}

/// Constructor hooks for the native stream codec and the Activity parser.
#[derive(Debug, Clone, Copy)]
pub struct Events {
    pub codec: fn() -> codec::Codec,
    /// A parser seeded with a running usage total, so a resumed Task adds to it.
    pub parser: fn(Usage) -> Inner,
}

/// Native Session storage layout, used only for optional, read-only path resolution.
#[derive(Debug, Clone, Copy)]
pub struct Sessions {
    /// The directory and filename convention this Harness uses.
    pub layout: Layout,
}

/// How a Harness derives its on-disk Session file from its working directory.
#[derive(Debug, Clone, Copy)]
pub enum Layout {
    /// Pi: `--<cwd with / -> ->--/<timestamp>_<sessionId>.jsonl`.
    Pi,
    /// Claude Code: `<cwd with /, . and space -> ->/<sessionId>.jsonl`.
    Claude,
    /// Codex: `YYYY/MM/DD/rollout-<timestamp>-<sessionId>.jsonl`, no cwd component.
    Codex,
}

/// Resolve `kind`'s launch arguments, with the requested model where it takes one.
pub fn launch_args(kind: HarnessKind, model: Option<&str>) -> Vec<String> {
    launch_args_for(&kind.harness(), model)
}

/// Resolve one Harness value's launch argument vector.
pub fn launch_args_for(harness: &Harness, model: Option<&str>) -> Vec<String> {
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
    fn every_kind_resolves_to_its_own_harness() {
        for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
            assert_eq!(kind.harness().kind, kind);
            assert_eq!(kind.harness().kind.executor_kind(), kind.executor_kind());
        }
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
    fn profiles_follow_the_append_capability_matrix() {
        let claude = HarnessKind::Claude.harness().profile;
        assert!(!claude.steer && !claude.native_follow_up);
        let codex = HarnessKind::Codex.harness().profile;
        assert!(codex.steer && !codex.native_follow_up && codex.turn_id_required);
        let pi = HarnessKind::Pi.harness().profile;
        assert!(pi.steer && pi.native_follow_up && !pi.turn_id_required);
    }

    #[test]
    fn every_kind_names_a_session_layout() {
        assert!(matches!(
            HarnessKind::Claude.harness().sessions.layout,
            Layout::Claude
        ));
        assert!(matches!(
            HarnessKind::Codex.harness().sessions.layout,
            Layout::Codex
        ));
        assert!(matches!(
            HarnessKind::Pi.harness().sessions.layout,
            Layout::Pi
        ));
    }
}
