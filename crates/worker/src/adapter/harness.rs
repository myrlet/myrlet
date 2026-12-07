//! Non-invasive native Harness Adapter for Claude Code, Codex, and Pi. The Worker supplies
//! only each Harness's own documented headless bidirectional invocation in the one
//! unrestricted launch mode (`harness-integration.md#launch-and-isolation`), passes the
//! startup prompt over the native input channel (never argv), and keeps stdin as the
//! native control pipe. No hooks, plugins, MCP servers, configuration rewrites, or
//! provider environment overrides.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use myrlet_protocol::{
    CancelState, ControlAnswer, ControlCapabilities, ControlReason, ExecutionRef, ExecutorKind,
    TaskControlPayload,
};
use tokio::sync::mpsc::Sender;

use super::native::state::Profile;
use super::native::{NativeLaunch, Opened, Registry};
use super::runner::ProcessRunner;
use super::{
    AdapterError, ExecutorAdapter, HandlingEnded, NativeSessionStart, SpawnSpec, StdinMode,
    SubmitRequest,
};
use crate::task_store::TaskPaths;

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

    /// The documented headless bidirectional invocation, with the requested model where the
    /// CLI takes it and Claude's restore. Codex takes the model and thread on `thread/start`
    /// or `thread/resume` instead. The prompt is never an argument.
    pub fn launch_args(self, preferred_model: Option<&str>, resume: Option<&str>) -> Vec<String> {
        let fixed: &[&str] = match self {
            Self::Claude => &[
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--dangerously-skip-permissions",
                "--replay-user-messages",
            ],
            Self::Codex => &["app-server"],
            Self::Pi => &["--mode", "rpc"],
        };
        let mut args: Vec<String> = fixed.iter().map(|arg| (*arg).to_owned()).collect();
        if let (Self::Claude | Self::Pi, Some(model)) = (self, preferred_model) {
            args.push("--model".to_owned());
            args.push(model.to_owned());
        }
        if let (Self::Claude, Some(session_id)) = (self, resume) {
            args.push("--resume".to_owned());
            args.push(session_id.to_owned());
        }
        args
    }

    /// The control behavior verified against this Harness (capability matrix).
    pub fn profile(self) -> Profile {
        let capabilities = ControlCapabilities {
            pause: true,
            resume: true,
            steer: self != Self::Claude,
            follow_up: true,
            pause_stops_tools: self != Self::Codex,
        };
        Profile {
            capabilities,
            acks_prompt: self != Self::Claude,
            native_follow_up: self == Self::Pi,
            clear_queue_on_pause: self == Self::Pi,
            turn_id_required: self == Self::Codex,
            pause_caveat: (self == Self::Codex).then_some(ControlReason::ToolsMayContinue),
        }
    }
}

/// Whether `id` is a native Session ID safe to pass to a Harness: `[A-Za-z0-9_-]`,
/// 1..=128 characters, never starting with `-` (it could be read as a flag).
pub fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && !id.starts_with('-')
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-')
}

/// Thin native Adapter over one Harness; process lifecycle and cancel come from
/// [`ProcessRunner`], native control from one driver per execution.
#[derive(Debug)]
pub struct HarnessCliAdapter {
    kind: HarnessKind,
    /// Operator-configured binary; otherwise the kind's name is resolved from `PATH`.
    program: PathBuf,
    runner: ProcessRunner,
    sessions: Arc<Registry>,
}

impl HarnessCliAdapter {
    pub fn new(kind: HarnessKind, program: Option<PathBuf>) -> Self {
        Self {
            kind,
            program: program.unwrap_or_else(|| PathBuf::from(kind.program())),
            runner: ProcessRunner::new(),
            sessions: Arc::default(),
        }
    }

    fn start_error(&self, diagnostic: impl Into<String>) -> AdapterError {
        AdapterError::Start {
            executor: self.kind.program().to_owned(),
            diagnostic: diagnostic.into(),
        }
    }

    /// The Session to restore, refused before launch when it cannot be passed safely.
    fn restore_id<'a>(
        &self,
        session: &'a NativeSessionStart,
    ) -> Result<Option<&'a str>, AdapterError> {
        match session {
            NativeSessionStart::Fresh => Ok(None),
            NativeSessionStart::Restore { .. } if self.kind == HarnessKind::Pi => Err(self
                .start_error(
                    "Pi Sessions are bound to their original directory and are never restored",
                )),
            NativeSessionStart::Restore { session_id } if !valid_session_id(session_id) => {
                Err(self.start_error("the native Session ID to restore is not a valid ID"))
            }
            NativeSessionStart::Restore { session_id } => Ok(Some(session_id)),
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
        let resume = self.restore_id(&req.native_session)?;
        let model = req.task.execution.preferred_model.clone();
        let args = self.kind.launch_args(model.as_deref(), resume);
        let paths = TaskPaths::new(&req.task_dir);
        let events = paths.events_path();
        let stderr = paths.stderr_path();
        // Native records are read only from what this execution appends.
        let start_offset = std::fs::symlink_metadata(&events).map_or(0, |meta| meta.len());
        let spec = SpawnSpec {
            program: &self.program,
            args: args.as_slice(),
            stdin: StdinMode::Control,
            // Each Task's default working directory is its own Task directory.
            current_dir: Some(&req.task_dir),
            stdout_path: &events,
            stderr_path: &stderr,
            timeout: req.task.execution.timeout_seconds.map(Duration::from_secs),
            hub_url: req.hub_url.as_deref(),
            hub_ca_file: req.hub_ca_file.as_deref(),
        };
        let spawned = self
            .runner
            .spawn(self.kind.program(), &req.task_id, spec, on_exit)?;
        let execution_ref = spawned.execution_ref.clone();
        let Some(stdin) = spawned.control_stdin else {
            let _ = self.runner.cancel(&execution_ref).await;
            return Err(self.start_error("the native control pipe was not created"));
        };
        let opened = self.sessions.start(NativeLaunch {
            kind: self.kind,
            task_id: req.task_id.clone(),
            execution_ref: execution_ref.clone(),
            stdin,
            phase: spawned.phase,
            events_path: events,
            start_offset,
            startup_prompt: req.startup_prompt,
            resume_thread: resume.map(str::to_owned),
            model,
            task_dir: req.task_dir,
            runner: self.runner.clone(),
        });
        match opened.await {
            Ok(Opened::Failed {
                diagnostic,
                terminated: true,
            }) => Err(self.start_error(diagnostic)),
            // Unconfirmed termination or an ordinary open converge through the ordinary end.
            _ => Ok(execution_ref),
        }
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        self.runner.cancel(execution_ref).await
    }

    async fn control(
        &self,
        execution_ref: &ExecutionRef,
        request: &TaskControlPayload,
    ) -> ControlAnswer {
        self.sessions.control(execution_ref, request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owned(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn launch_arguments_are_the_documented_bidirectional_invocations() {
        assert_eq!(
            HarnessKind::Claude.launch_args(None, None),
            owned(&[
                "-p",
                "--input-format",
                "stream-json",
                "--output-format",
                "stream-json",
                "--verbose",
                "--dangerously-skip-permissions",
                "--replay-user-messages",
            ])
        );
        assert_eq!(
            HarnessKind::Codex.launch_args(None, None),
            owned(&["app-server"])
        );
        assert_eq!(
            HarnessKind::Pi.launch_args(None, None),
            owned(&["--mode", "rpc"])
        );
    }

    #[test]
    fn model_and_restore_pass_unchanged_as_separate_arguments() {
        let claude = HarnessKind::Claude.launch_args(Some("m-1"), Some("abc-123"));
        assert_eq!(
            &claude[claude.len() - 4..],
            owned(&["--model", "m-1", "--resume", "abc-123"])
        );
        let pi = HarnessKind::Pi.launch_args(Some("m-1"), None);
        assert_eq!(pi, owned(&["--mode", "rpc", "--model", "m-1"]));
        // Codex takes both on the native thread request.
        assert_eq!(
            HarnessKind::Codex.launch_args(Some("m-1"), Some("t")),
            owned(&["app-server"])
        );
        for kind in [HarnessKind::Claude, HarnessKind::Codex, HarnessKind::Pi] {
            let args = kind.launch_args(None, None);
            for forbidden in ["--session", "--session-dir", "--session-id", "--fork", "-c"] {
                assert!(
                    !args.iter().any(|arg| arg == forbidden),
                    "{kind:?}: {forbidden}"
                );
            }
        }
    }

    #[test]
    fn session_ids_are_validated_before_reaching_argv() {
        assert!(valid_session_id("01a24ec8-5108_x"));
        for bad in ["", "-r", "a b", "a/../b", &"x".repeat(129)] {
            assert!(!valid_session_id(bad), "{bad:?}");
        }
    }

    #[test]
    fn capabilities_follow_the_capability_matrix() {
        let claude = HarnessKind::Claude.profile().capabilities;
        assert!(!claude.steer && claude.follow_up && claude.pause_stops_tools);
        let codex = HarnessKind::Codex.profile();
        assert!(codex.capabilities.steer && !codex.capabilities.pause_stops_tools);
        assert_eq!(codex.pause_caveat, Some(ControlReason::ToolsMayContinue));
        let pi = HarnessKind::Pi.profile();
        assert!(pi.capabilities.steer && pi.native_follow_up && pi.clear_queue_on_pause);
    }
}
