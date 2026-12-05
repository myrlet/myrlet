//! Non-invasive Harness CLI Adapter for Claude Code, Codex, and Pi: the only thing the
//! Worker supplies is the Harness' own documented non-interactive invocation in the one
//! unrestricted launch mode (`harness-integration.md#launch-and-isolation`). No hooks,
//! plugins, MCP servers, provider environment overrides, Session/Workspace management, or output parsing.

use std::path::PathBuf;
use std::time::Duration;

use async_trait::async_trait;
use myrlet_protocol::CancelState;
use myrlet_protocol::ExecutionRef;
use myrlet_protocol::ExecutorKind;
use tokio::sync::mpsc::Sender;

use super::runner::ProcessRunner;
use super::{AdapterError, ExecutorAdapter, HandlingEnded, SpawnSpec, SubmitRequest};
use crate::task_store::TaskPaths;

/// The Harness CLI families V1 can start non-interactively.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HarnessKind {
    Claude,
    Codex,
    Pi,
}

impl HarnessKind {
    /// The Harness CLI family for a configured kind, or `None` for plain `process`.
    pub fn for_kind(kind: ExecutorKind) -> Option<Self> {
        match kind {
            ExecutorKind::Claude => Some(Self::Claude),
            ExecutorKind::Codex => Some(Self::Codex),
            ExecutorKind::Pi => Some(Self::Pi),
            ExecutorKind::Process => None,
        }
    }

    /// Adapter kind for this CLI family.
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

    /// The one documented unrestricted, non-interactive invocation.
    fn launch_args(self) -> &'static [&'static str] {
        match self {
            Self::Claude => &[
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--dangerously-skip-permissions",
            ],
            Self::Codex => &[
                "exec",
                "--json",
                "--dangerously-bypass-approvals-and-sandbox",
            ],
            Self::Pi => &["-p", "--mode", "json"],
        }
    }

    /// Model-selection flag this CLI documents.
    fn model_flag(self) -> Option<&'static str> {
        match self {
            Self::Claude | Self::Codex | Self::Pi => Some("--model"),
        }
    }

    /// The launch flags followed by the requested model (only when the CLI accepts one and
    /// the Task named one), then the startup prompt as the final argument.
    fn command_args(self, prompt: &str, preferred_model: Option<&str>) -> Vec<String> {
        let mut args: Vec<String> = self
            .launch_args()
            .iter()
            .map(|arg| (*arg).to_owned())
            .collect();
        if let (Some(flag), Some(model)) = (self.model_flag(), preferred_model) {
            args.push(flag.to_owned());
            args.push(model.to_owned());
        }
        args.push(prompt.to_owned());
        args
    }
}

/// Thin Adapter over one Harness CLI; process lifecycle and cancel come from
/// [`ProcessRunner`], so every Harness shares one implementation.
#[derive(Debug)]
pub struct HarnessCliAdapter {
    kind: HarnessKind,
    /// Operator-configured binary; otherwise the kind's name is resolved from `PATH`.
    program: PathBuf,
    runner: ProcessRunner,
}

impl HarnessCliAdapter {
    pub fn new(kind: HarnessKind, program: Option<PathBuf>) -> Self {
        Self {
            kind,
            program: program.unwrap_or_else(|| PathBuf::from(kind.program())),
            runner: ProcessRunner::new(),
        }
    }
}

#[async_trait]
impl ExecutorAdapter for HarnessCliAdapter {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        let prompt = req.startup_prompt.clone();
        let args = self
            .kind
            .command_args(&prompt, req.task.execution.preferred_model.as_deref());
        let events = TaskPaths::new(&req.task_dir).events_path();
        let stderr = TaskPaths::new(&req.task_dir).stderr_path();
        let spec = SpawnSpec {
            program: &self.program,
            args: args.as_slice(),
            stdin_prompt: None,
            stdout_path: &events,
            stderr_path: &stderr,
            timeout: req.task.execution.timeout_seconds.map(Duration::from_secs),
            hub_url: req.hub_url.as_deref(),
            hub_ca_file: req.hub_ca_file.as_deref(),
        };
        self.runner
            .spawn(self.kind.program(), &req.task_id, spec, on_exit)
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        self.runner.cancel(execution_ref).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The documented non-interactive launch commands, independent of the implementation.
    fn documented_launch_args(kind: HarnessKind) -> Vec<&'static str> {
        match kind {
            HarnessKind::Claude => vec![
                "-p",
                "--output-format",
                "stream-json",
                "--verbose",
                "--dangerously-skip-permissions",
            ],
            HarnessKind::Codex => vec![
                "exec",
                "--json",
                "--dangerously-bypass-approvals-and-sandbox",
            ],
            HarnessKind::Pi => vec!["-p", "--mode", "json"],
        }
    }

    fn owned(args: Vec<&str>) -> Vec<String> {
        args.into_iter().map(str::to_owned).collect()
    }

    #[test]
    fn launch_arguments_are_the_documented_non_interactive_invocations() {
        for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
            let mut expected = owned(documented_launch_args(kind));
            expected.push("assembled prompt".to_owned());
            assert_eq!(
                kind.command_args("assembled prompt", None),
                expected,
                "{kind:?} must use exactly its documented launch arguments"
            );
        }
    }

    #[test]
    fn the_startup_prompt_is_always_the_final_argument() {
        for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
            for model in [None, Some("model-x")] {
                let args = kind.command_args("assembled prompt", model);
                assert_eq!(
                    args.last().map(String::as_str),
                    Some("assembled prompt"),
                    "{kind:?} must pass the startup prompt unchanged as its final argument"
                );
            }
        }
    }

    #[test]
    fn a_model_is_passed_only_through_the_supported_flag_before_the_prompt() {
        for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
            let mut expected = owned(documented_launch_args(kind));
            expected.push("--model".to_owned());
            expected.push("model-x".to_owned());
            expected.push("assembled prompt".to_owned());
            assert_eq!(
                kind.command_args("assembled prompt", Some("model-x")),
                expected,
                "{kind:?} must accept a model only through its documented flag"
            );
        }
    }

    #[test]
    fn an_absent_model_omits_the_flag_for_every_harness() {
        for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
            let args = kind.command_args("assembled prompt", None);
            assert!(
                !args.iter().any(|arg| arg == "--model"),
                "{kind:?} must omit --model when the Task supplies none"
            );
        }
    }
}
