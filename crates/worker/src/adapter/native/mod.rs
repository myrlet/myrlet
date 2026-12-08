//! Native bidirectional Harness sessions: one driver task per execution owns the child's
//! stdin, follows `events.jsonl` for native records, and serializes control, settlement and
//! closing through the pure [`state::Machine`].

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use myrlet_protocol::{
    ControlAnswer, ControlOutcome, ControlReason, ExecutionRef, TaskControlPayload, TaskId,
    NATIVE_CONTROL_BOUND_MS,
};
use tokio::process::ChildStdin;
use tokio::sync::{mpsc, oneshot, watch};

use super::harness::HarnessKind;
use super::runner::{ExecutionPhase, ProcessRunner};

mod claude;
mod codec;
mod codex;
mod driver;
mod follow;
mod open;
mod pi;
mod recent;
pub mod state;

/// Ended executions remembered to answer `noLiveExecution` rather than `controlChannelLost`.
const ENDED_REMEMBERED: usize = 2 * myrlet_protocol::MAX_SLOTS as usize;
/// The adapter-side bound on one control answer, above every machine bound and below the
/// Hub's reply timeout.
const ANSWER_BOUND: Duration = Duration::from_millis(NATIVE_CONTROL_BOUND_MS);

/// Everything one driver needs.
#[derive(Debug)]
pub struct NativeLaunch {
    pub kind: HarnessKind,
    pub task_id: TaskId,
    pub execution_ref: ExecutionRef,
    pub stdin: ChildStdin,
    pub phase: watch::Receiver<ExecutionPhase>,
    pub events_path: PathBuf,
    /// Length of `events.jsonl` before the child started.
    pub start_offset: u64,
    pub startup_prompt: String,
    pub model: Option<String>,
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

struct ControlMsg {
    request: TaskControlPayload,
    reply: oneshot::Sender<ControlAnswer>,
}

/// The live drivers of one adapter.
#[derive(Debug, Default)]
pub struct Registry {
    live: Mutex<HashMap<ExecutionRef, mpsc::Sender<ControlMsg>>>,
    /// The execution phase, recorded before the driver owns it. A control request can arrive
    /// after the process group ended but before the driver deregisters, so the phase tells
    /// the registry there is no live execution instead of reporting an unknown delivery.
    phases: Mutex<HashMap<ExecutionRef, watch::Receiver<ExecutionPhase>>>,
    ended: Mutex<VecDeque<ExecutionRef>>,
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
        let execution_ref = launch.execution_ref.clone();
        lock(&self.live).insert(execution_ref.clone(), commands_tx);
        lock(&self.phases).insert(execution_ref.clone(), launch.phase.clone());
        let registry = Arc::clone(self);
        tokio::spawn(async move {
            driver::run(launch, commands, opened_tx).await;
            registry.finished(&execution_ref);
        });
        opened
    }

    /// Relay one control request to its execution's driver.
    pub async fn control(
        &self,
        execution_ref: &ExecutionRef,
        request: &TaskControlPayload,
    ) -> ControlAnswer {
        // The runner marks the phase ended before it reports the end of handling, so this
        // answers `noLiveExecution` for the window before the driver deregisters instead of
        // sending a request that can only time out as an unknown delivery.
        let ended_phase = lock(&self.phases).get(execution_ref).is_some_and(|phase| {
            matches!(
                *phase.borrow(),
                ExecutionPhase::Ended | ExecutionPhase::Unresolved
            )
        });
        if ended_phase {
            return ControlAnswer::bare(
                ControlOutcome::Unavailable,
                ControlReason::NoLiveExecution,
            );
        }
        let sender = lock(&self.live).get(execution_ref).cloned();
        let Some(sender) = sender else {
            let reason = if lock(&self.ended).contains(execution_ref) {
                ControlReason::NoLiveExecution
            } else {
                // Never started by this Worker process (for example before a restart).
                ControlReason::ControlChannelLost
            };
            return ControlAnswer::bare(ControlOutcome::Unavailable, reason);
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
        lock(&self.live).remove(execution_ref);
        lock(&self.phases).remove(execution_ref);
        let mut ended = lock(&self.ended);
        if ended.len() >= ENDED_REMEMBERED {
            ended.pop_front();
        }
        ended.push_back(execution_ref.clone());
    }
}

fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Worker-clock milliseconds.
fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}
