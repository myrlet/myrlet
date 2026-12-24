//! One live driver per execution: it owns the child's stdin, follows `events.jsonl` for
//! native records, and serializes control, settlement and closing through the pure
//! [`state::Machine`]. The [`Harness`] value supplies every Harness-specific detail.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use protocol::{
    CompletionPolicy, ControlAnswer, ControlOutcome, ControlReason, ExecutionRef,
    TaskControlPayload, TaskId, NATIVE_CONTROL_BOUND_MS,
};
use tokio::sync::{mpsc, oneshot, watch};

use super::driver;
use super::{Harness, RoundSignal};
use crate::activity::tail::RoundBoundaryStore;
use crate::adapter::runner::{ExecutionPhase, ProcessRunner};
use crate::harness::codec::Codec;
use crate::harness::state::{Machine, Native, Span};
use crate::shim::ControlInput;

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
    pub stdin: ControlInput,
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
    /// Lifecycle transitions the driver observes, in serialized order. Absent for a driver
    /// built without a runtime that reports Rounds.
    pub lifecycle: Option<mpsc::UnboundedSender<RoundSignal>>,
    /// One-way immutable Round boundaries for Activity provenance.
    pub activity_boundaries: Option<Arc<RoundBoundaryStore>>,
}

/// Everything a restarted Worker needs to attach a new live driver to a surviving shim.
#[derive(Debug)]
pub struct NativeResume {
    pub harness: Harness,
    pub task_id: TaskId,
    pub execution_ref: ExecutionRef,
    pub stdin: ControlInput,
    pub phase: watch::Receiver<ExecutionPhase>,
    pub events_path: PathBuf,
    pub task_dir: PathBuf,
    pub completion_policy: CompletionPolicy,
    pub runner: ProcessRunner,
    pub lifecycle: Option<mpsc::UnboundedSender<RoundSignal>>,
    pub activity_boundaries: Option<Arc<RoundBoundaryStore>>,
    pub machine: Machine,
    pub codec: Codec,
    pub replay: Vec<(Span, Vec<Native>)>,
    pub follow_offset: u64,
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
        /// The open itself was rejected/unanswered/undelivered or timed out, independent of
        /// the Runner's natural-exit classification.
        start_failure: bool,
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
    /// Live driver tasks, aborted when the Worker process closes its runtime surface.
    drivers: Mutex<HashMap<ExecutionRef, tokio::task::AbortHandle>>,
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
    /// The claiming Task.
    task_id: TaskId,
    /// The driver's latest control availability; `None` once it ended.
    control: watch::Receiver<Option<bool>>,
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
    pub fn start(
        self: &Arc<Self>,
        launch: NativeLaunch,
    ) -> (oneshot::Receiver<Opened>, tokio::task::JoinHandle<()>) {
        let (opened_tx, opened) = oneshot::channel();
        let (commands_tx, commands) = mpsc::channel(8);
        let (control_tx, control) = watch::channel(None);
        let execution_ref = launch.execution_ref.clone();
        let task_id = launch.task_id.clone();
        lock(&self.state).live.insert(
            execution_ref.clone(),
            Live {
                commands: commands_tx,
                phase: launch.phase.clone(),
                task_id,
                control,
            },
        );
        let registry = Arc::clone(self);
        let (go_tx, go_rx) = oneshot::channel();
        let driver_ref = execution_ref.clone();
        let driver = tokio::spawn(async move {
            if go_rx.await.is_err() {
                return;
            }
            driver::run(launch, commands, opened_tx, control_tx).await;
            registry.finished(&driver_ref);
        });
        lock_map(&self.drivers).insert(execution_ref.clone(), driver.abort_handle());
        let _ = go_tx.send(());
        (opened, driver)
    }

    /// Attach a live driver to an execution recovered from a surviving shim.
    pub fn start_recovered(self: &Arc<Self>, resume: NativeResume) {
        let (commands_tx, commands) = mpsc::channel(8);
        let (control_tx, control) = watch::channel(None);
        let execution_ref = resume.execution_ref.clone();
        let task_id = resume.task_id.clone();
        lock(&self.state).live.insert(
            execution_ref.clone(),
            Live {
                commands: commands_tx,
                phase: resume.phase.clone(),
                task_id,
                control,
            },
        );
        let registry = Arc::clone(self);
        let (go_tx, go_rx) = oneshot::channel();
        let driver_ref = execution_ref.clone();
        let driver = tokio::spawn(async move {
            if go_rx.await.is_err() {
                return;
            }
            driver::run_recovered(resume, commands, control_tx).await;
            registry.finished(&driver_ref);
        });
        lock_map(&self.drivers).insert(execution_ref.clone(), driver.abort_handle());
        let _ = go_tx.send(());
    }

    /// Abort every live driver task so the runtime can drop its session/control state on
    /// shutdown while the preserved shim and Harness processes keep running.
    pub fn abort_all(&self) {
        let handles: Vec<_> = lock_map(&self.drivers).drain().map(|(_, h)| h).collect();
        for handle in handles {
            handle.abort();
        }
    }

    /// The Task IDs of live executions whose native control channel is currently usable, for
    /// the heartbeat's actionable-idle freshness sample.
    ///
    /// Only the driver's serialized `control_available` flag is sampled — never an Execution
    /// state — and an execution that ended, latched Close or lost its control is omitted, so
    /// unknown is never reported as actionable.
    pub fn live_control(&self) -> Vec<TaskId> {
        let state = lock(&self.state);
        state
            .live
            .values()
            .filter(|live| {
                matches!(*live.phase.borrow(), ExecutionPhase::Running)
                    && *live.control.borrow() == Some(true)
            })
            .map(|live| live.task_id.clone())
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
        lock_map(&self.drivers).remove(execution_ref);
    }
}

fn lock_map(
    mutex: &Mutex<HashMap<ExecutionRef, tokio::task::AbortHandle>>,
) -> std::sync::MutexGuard<'_, HashMap<ExecutionRef, tokio::task::AbortHandle>> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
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
            task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            request_id: "request_1".into(),
            operation: protocol::ControlOperation::Append,
            message: Some("follow up".into()),
            after_round: None,
        };
        let control = || registry.control(&id, &request);
        let unavailable = |reason| ControlAnswer::bare(ControlOutcome::Unavailable, reason);
        assert_eq!(
            control().await,
            unavailable(ControlReason::ControlChannelLost)
        );

        let (commands, mut inbox) = mpsc::channel(1);
        let (phase, observed) = watch::channel(ExecutionPhase::Running);
        let (_control_tx, available) = watch::channel(Some(true));
        lock(&registry.state).live.insert(
            id.clone(),
            Live {
                commands,
                phase: observed,
                task_id: TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
                control: available,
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

    #[tokio::test]
    async fn live_control_reports_only_usable_executions() {
        let registry = Registry::default();
        let live = ExecutionRef::new("exec_live");
        let closing = ExecutionRef::new("exec_closing");
        let (live_tx, live_control) = watch::channel(Some(true));
        let (_closing_tx, closing_control) = watch::channel(Some(false));
        let (_sender, phase) = watch::channel(ExecutionPhase::Running);
        {
            let mut state = lock(&registry.state);
            state.live.insert(
                live.clone(),
                Live {
                    commands: mpsc::channel(1).0,
                    phase: phase.clone(),
                    task_id: TaskId::new("AAAA000000000001").unwrap(),
                    control: live_control,
                },
            );
            state.live.insert(
                closing,
                Live {
                    commands: mpsc::channel(1).0,
                    phase,
                    task_id: TaskId::new("AAAA000000000002").unwrap(),
                    control: closing_control,
                },
            );
        }
        assert_eq!(
            registry.live_control(),
            vec![TaskId::new("AAAA000000000001").unwrap()]
        );
        // A driver that loses durability or ends publishes `None` and drops out.
        live_tx.send_replace(None);
        assert!(registry.live_control().is_empty());
    }
}
