//! One live driver per execution: it owns the child's stdin, follows `events.jsonl` for
//! native records, and serializes control, settlement and closing through the pure
//! [`state::Machine`]. The [`Harness`] value supplies every Harness-specific detail.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::{
    CompletionPolicy, ControlAnswer, ControlOutcome, ControlReason, ExecutionRef, ExecutionState,
    TaskControlPayload, TaskId, NATIVE_CONTROL_BOUND_MS,
};
use tokio::process::ChildStdin;
use tokio::sync::{mpsc, oneshot, watch};

use super::driver;
use super::Harness;
use crate::adapter::runner::{ExecutionPhase, ProcessRunner};

/// Ended executions remembered to answer `noLiveExecution` rather than `controlChannelLost`.
const ENDED_REMEMBERED: usize = 2 * protocol::MAX_SLOTS as usize;
/// The adapter-side bound on one control answer, above every machine bound and below the
/// Hub's reply timeout.
const ANSWER_BOUND: Duration = Duration::from_millis(NATIVE_CONTROL_BOUND_MS);

/// Everything one driver needs.
#[derive(Debug)]
pub struct NativeLaunch {
    pub harness: Harness,
    pub task_id: TaskId,
    pub execution_ref: ExecutionRef,
    pub stdin: ChildStdin,
    pub phase: watch::Receiver<ExecutionPhase>,
    pub events_path: PathBuf,
    /// Length of `events.jsonl` before the child started.
    pub start_offset: u64,
    pub startup_prompt: String,
    pub model: Option<String>,
    /// The immutable Task completion policy; `manual` retains the execution between turns.
    pub completion_policy: CompletionPolicy,
    pub task_dir: PathBuf,
    pub runner: ProcessRunner,
}

/// How the native Session open ended, reported to `submit`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    /// The Session is open and the startup prompt was handed over.
    Ready,
    /// The Session never opened (no startup prompt was handed over, or the Harness exited
    /// before starting). `terminated` reports whether the group was observed gone, so the
    /// start-failure path is truthful.
    Failed {
        diagnostic: String,
        terminated: bool,
    },
}

pub(crate) struct ControlMsg {
    pub(crate) request: TaskControlPayload,
    pub(crate) reply: oneshot::Sender<ControlAnswer>,
}

/// The live drivers of one adapter, plus a bounded memory of the executions that ended.
#[derive(Debug, Default)]
pub struct Registry {
    state: Mutex<State>,
}

#[derive(Debug, Default)]
struct State {
    /// One entry per live execution: its control channel and observed phase.
    live: HashMap<ExecutionRef, Live>,
    /// Ended executions remembered to answer `noLiveExecution` rather than `controlChannelLost`.
    ended: VecDeque<ExecutionRef>,
}

#[derive(Debug)]
struct Live {
    commands: mpsc::Sender<ControlMsg>,
    /// The execution phase, recorded before the driver owns it. A control request can arrive
    /// after the process group ended but before the driver deregisters, so the phase tells
    /// the registry there is no live execution instead of reporting an unknown delivery.
    phase: watch::Receiver<ExecutionPhase>,
    /// The claiming Task and whether its policy makes it a manual execution.
    task_id: TaskId,
    manual: bool,
    /// The driver's latest published execution observation; `None` once it ended.
    state: watch::Receiver<Option<ExecutionState>>,
}

impl std::fmt::Debug for ControlMsg {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ControlMsg")
            .field("request", &self.request)
            .finish()
    }
}

impl Registry {
    /// Start the driver of one spawned execution; resolves once the Session opened (and the
    /// startup prompt was handed over) or failed.
    pub fn start(self: &Arc<Self>, launch: NativeLaunch) -> oneshot::Receiver<Opened> {
        let (opened_tx, opened) = oneshot::channel();
        let (commands_tx, commands) = mpsc::channel(8);
        let (state_tx, state) = watch::channel(None);
        let execution_ref = launch.execution_ref.clone();
        let task_id = launch.task_id.clone();
        let manual = launch.completion_policy == CompletionPolicy::Manual;
        lock(&self.state).live.insert(
            execution_ref.clone(),
            Live {
                commands: commands_tx,
                phase: launch.phase.clone(),
                task_id,
                manual,
                state,
            },
        );
        let registry = Arc::clone(self);
        tokio::spawn(async move {
            driver::run(launch, commands, opened_tx, state_tx).await;
            registry.finished(&execution_ref);
        });
        opened
    }

    /// The latest execution observation of every live manual execution, for the heartbeat.
    ///
    /// A manual execution that ended, or whose control channel was lost, publishes `None`
    /// and is omitted, so unknown is never reported as `idle`. Sampling acquires in-memory
    /// locks only and never waits on native I/O.
    pub fn execution_states(&self) -> Vec<(TaskId, ExecutionState)> {
        let state = lock(&self.state);
        state
            .live
            .values()
            .filter(|live| live.manual)
            .filter_map(|live| {
                live.state
                    .borrow()
                    .as_ref()
                    .map(|state| (live.task_id.clone(), *state))
            })
            .collect()
    }

    /// Relay one control request to its execution's driver.
    pub async fn control(
        &self,
        execution_ref: &ExecutionRef,
        request: &TaskControlPayload,
    ) -> ControlAnswer {
        // Sample phase and driver together; the runner can observe exit before deregistration.
        let sender = {
            let state = lock(&self.state);
            let Some(live) = state.live.get(execution_ref) else {
                let reason = if state.ended.contains(execution_ref) {
                    ControlReason::NoLiveExecution
                } else {
                    // Never started by this Worker process (for example before a restart).
                    ControlReason::ControlChannelLost
                };
                return ControlAnswer::bare(ControlOutcome::Unavailable, reason);
            };
            if matches!(
                *live.phase.borrow(),
                ExecutionPhase::Ended | ExecutionPhase::Unresolved
            ) {
                return ControlAnswer::bare(
                    ControlOutcome::Unavailable,
                    ControlReason::NoLiveExecution,
                );
            }
            live.commands.clone()
        };
        let (reply, answer) = oneshot::channel();
        let message = ControlMsg {
            request: request.clone(),
            reply,
        };
        if sender.send(message).await.is_err() {
            return ControlAnswer::bare(
                ControlOutcome::Unavailable,
                ControlReason::NoLiveExecution,
            );
        }
        match tokio::time::timeout(ANSWER_BOUND, answer).await {
            Ok(Ok(answer)) => answer,
            // The driver ended before answering: the native effect is unknown.
            _ => ControlAnswer::bare(
                ControlOutcome::Uncertain,
                ControlReason::NativeDeliveryUnknown,
            ),
        }
    }

    fn finished(&self, execution_ref: &ExecutionRef) {
        // Retiring the live entry and remembering it happen together, so a concurrent request
        // sees either the live execution or the ended history, never neither.
        let mut state = lock(&self.state);
        state.live.remove(execution_ref);
        if state.ended.len() >= ENDED_REMEMBERED {
            state.ended.pop_front();
        }
        state.ended.push_back(execution_ref.clone());
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn phase_and_retirement_distinguish_ended_from_unknown_executions() {
        let registry = Registry::default();
        let id = ExecutionRef::new("exec_1");
        let request = TaskControlPayload {
            task_id: TaskId::new("task_1"),
            request_id: "request_1".into(),
            operation: protocol::ControlOperation::Append,
            message: Some("follow up".into()),
            delivery: None,
        };
        let control = || registry.control(&id, &request);
        let unavailable = |reason| ControlAnswer::bare(ControlOutcome::Unavailable, reason);
        assert_eq!(
            control().await,
            unavailable(ControlReason::ControlChannelLost)
        );

        let (commands, mut inbox) = mpsc::channel(1);
        let (phase, observed) = watch::channel(ExecutionPhase::Running);
        let (_state_tx, state) = watch::channel(Some(ExecutionState::Idle));
        lock(&registry.state).live.insert(
            id.clone(),
            Live {
                commands,
                phase: observed,
                task_id: TaskId::new("task_1"),
                manual: true,
                state,
            },
        );
        for terminal in [ExecutionPhase::Unresolved, ExecutionPhase::Ended] {
            phase.send_replace(terminal);
            assert_eq!(control().await, unavailable(ControlReason::NoLiveExecution));
            assert!(matches!(
                inbox.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));
        }
        registry.finished(&id);
        assert_eq!(control().await, unavailable(ControlReason::NoLiveExecution));
        for i in 0..ENDED_REMEMBERED {
            registry.finished(&ExecutionRef::new(format!("other_{i}")));
        }
        assert_eq!(
            control().await,
            unavailable(ControlReason::ControlChannelLost)
        );
    }
}
