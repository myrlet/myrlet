//! Rebuild a live driver or checkpoint a dead execution, never resending old commands.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use protocol::TaskId;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use super::{actions::checkpoint, publish, Action, Driver};
use crate::activity::tail::RoundBoundaryStore;
use crate::harness::control::{ControlMsg, NativeResume};
use crate::harness::state::{Machine, Span, RESPONSE_BOUND};
use crate::harness::{follow, RoundSignal};

/// Drive one execution rebuilt from a surviving shim: replay the durable open-boundary's
/// native records, then continue live observation and control.
pub(crate) async fn run_recovered(
    resume: NativeResume,
    mut commands: mpsc::Receiver<ControlMsg>,
    published: watch::Sender<Option<bool>>,
) {
    let NativeResume {
        task_id,
        execution_ref,
        stdin,
        phase,
        events_path,
        runner,
        lifecycle,
        activity_boundaries,
        machine,
        codec,
        replay,
        follow_offset,
    } = resume;
    let lines = follow::follow(events_path, follow_offset, phase.clone());
    let mut driver = Driver {
        published,
        task_id,
        execution_ref,
        codec,
        stdin: Some(stdin),
        lines,
        phase,
        runner,
        machine,
        replies: HashMap::new(),
        timers: Vec::new(),
        next_call: 0,
        terminating: false,
        blind: false,
        write_bound: RESPONSE_BOUND,
        lifecycle,
        activity_boundaries,
        persistence_lost: false,
        pending_facts: None,
    };
    for (span, events) in replay {
        driver.machine.observe(span);
        for event in events {
            let actions = driver.machine.native(event);
            driver.perform_replay(actions).await;
        }
    }
    let actions = driver.machine.resume_drain();
    driver.perform_replay(actions).await;
    driver.serve(&mut commands).await;
}

/// Replay the remaining native records of an execution whose shim/Harness is already gone,
/// checkpointing any newly observed lifecycle transition before the runtime converges Finish.
pub(crate) async fn replay_dead(
    machine: &mut Machine,
    replay: Vec<(Span, Vec<crate::harness::state::Native>)>,
    task_id: &TaskId,
    lifecycle: Option<&mpsc::UnboundedSender<RoundSignal>>,
    activity_boundaries: Option<&Arc<RoundBoundaryStore>>,
) {
    let mut pending_facts: Option<crate::harness::RoundFacts> = None;
    for (span, events) in replay {
        machine.observe(span);
        for event in events {
            let actions = machine.native(event);
            for action in actions {
                match action {
                    Action::RoundFacts { text, usage } => {
                        pending_facts = Some(crate::harness::RoundFacts { text, usage });
                    }
                    Action::Lifecycle { event, end_offset } => {
                        let _ = checkpoint(
                            task_id,
                            activity_boundaries.map(Arc::as_ref),
                            lifecycle,
                            &mut pending_facts,
                            event,
                            end_offset,
                        )
                        .await;
                    }
                    _ => {}
                }
            }
        }
    }
}

impl Driver {
    /// Perform one replayed transition: old native writes are never repeated, while a
    /// settlement observed during the disconnected window is checkpointed and any resulting
    /// ordinary close action is honored.
    pub(super) async fn perform_replay(&mut self, actions: Vec<Action>) {
        let mut queue: VecDeque<Action> = actions.into();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Native { .. } => {}
                Action::CloseStdin => {
                    if let Some(input) = self.stdin.take() {
                        input.close().await;
                    }
                }
                Action::Terminate => self.terminate(),
                Action::Reply { .. } => {}
                Action::Arm { timer, after } => {
                    self.timers.push((Instant::now() + after, timer));
                }
                Action::RoundFacts { text, usage } => {
                    self.pending_facts = Some(crate::harness::RoundFacts { text, usage });
                }
                Action::Lifecycle { event, end_offset } => {
                    self.emit_lifecycle(event, end_offset).await;
                    if self.persistence_lost {
                        self.published.send_replace(None);
                        return;
                    }
                }
            }
        }
        publish(&self.machine, &self.published);
    }
}
