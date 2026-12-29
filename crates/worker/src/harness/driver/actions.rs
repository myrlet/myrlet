//! Apply ordered machine effects and checkpoint observed lifecycle boundaries.

use std::collections::VecDeque;

use protocol::{LifecycleEvent, TaskId};
use tokio::sync::{mpsc, oneshot};
use tokio::time::Instant;

use super::{publish, Action, Driver, PERSIST_BOUND};
use crate::activity::tail::RoundBoundaryStore;
use crate::harness::codec::RecoveryCheckpoint;
use crate::harness::state::Written;
use crate::harness::{RoundFacts, RoundSignal};

impl Driver {
    /// Perform actions in order, feeding write results back into the machine.
    pub(super) async fn perform(&mut self, actions: Vec<Action>) {
        let mut queue: VecDeque<Action> = actions.into();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Native { op, command } => {
                    if self.persistence_lost {
                        // Never start native work whose lifecycle boundary could not be made
                        // durable: fail closed instead.
                        continue;
                    }
                    let result = match self.codec.encode(op, &command) {
                        None => Written::NoActiveTurn,
                        Some(encoded) if self.write(&encoded.bytes).await => {
                            if encoded.staged {
                                Written::Staged
                            } else {
                                Written::Ok
                            }
                        }
                        Some(_) => Written::Failed,
                    };
                    queue.extend(self.machine.written(op, result));
                }
                Action::CloseStdin => {
                    // Closing stdin is EOF: the Harness's orderly shutdown request.
                    if let Some(input) = self.stdin.take() {
                        input.close().await;
                    }
                }
                Action::Terminate => self.terminate(),
                Action::Reply { call, answer } => {
                    // After a lost persistence confirmation the durable state is unknown, so
                    // no caller is acknowledged: dropping the sender resolves the wait as
                    // uncertain instead of falsely reporting an accepted transition.
                    if self.persistence_lost {
                        continue;
                    }
                    if let Some(reply) = self.replies.remove(&call) {
                        publish(&self.machine, &self.published);
                        let _ = reply.send(answer);
                    }
                }
                Action::Arm { timer, after } => self.timers.push((Instant::now() + after, timer)),
                Action::RoundFacts { text, usage } => {
                    self.pending_facts = Some(crate::harness::RoundFacts { text, usage });
                }
                Action::Lifecycle { event, end_offset } => {
                    let settled = matches!(event, LifecycleEvent::Settle { .. });
                    self.emit_lifecycle(event, end_offset).await;
                    if settled {
                        self.codec.round_settled();
                    }
                    if self.persistence_lost {
                        self.replies.clear();
                        self.published.send_replace(None);
                        self.stdin = None;
                        self.terminate();
                        return;
                    }
                }
            }
        }
        // A later no-op (notably resume_drain) cannot restore control after a
        // failed checkpoint. Still process any remaining lifecycle evidence.
        if !self.persistence_lost {
            publish(&self.machine, &self.published);
        }
    }

    /// Hand one lifecycle event to the runtime and await its durable confirmation boundedly
    /// before any later action (and therefore any reply) is performed.
    ///
    /// A lost confirmation is unsafe: the durable state is unknown, so the driver stops
    /// accepting native work and converges through the ordinary close path.
    async fn emit_lifecycle(&mut self, event: LifecycleEvent, end_offset: u64) {
        let checkpoint_state = match &event {
            LifecycleEvent::Begin { .. } => self.opening_checkpoint.take(),
            LifecycleEvent::Settle { .. } => Some(RecoveryCheckpoint::capture(
                end_offset,
                self.machine.recovery_capabilities(),
                &self.codec,
            )),
            _ => None,
        };
        if !checkpoint(
            &self.task_id,
            self.activity_boundaries.as_deref(),
            self.lifecycle.as_ref(),
            &mut self.pending_facts,
            event,
            end_offset,
            checkpoint_state,
        )
        .await
        {
            self.persistence_lost = true;
        }
    }
}

/// Publish provenance one way, then await durable lifecycle confirmation. Only a
/// Settle consumes the facts accumulated for the open Round.
pub(super) async fn checkpoint(
    task_id: &TaskId,
    boundaries: Option<&RoundBoundaryStore>,
    lifecycle: Option<&mpsc::UnboundedSender<RoundSignal>>,
    pending_facts: &mut Option<RoundFacts>,
    event: LifecycleEvent,
    end_offset: u64,
    checkpoint: Option<RecoveryCheckpoint>,
) -> bool {
    if let Some(boundaries) = boundaries {
        match &event {
            LifecycleEvent::Begin { round_number, .. } => {
                boundaries.begin(task_id.clone(), *round_number, end_offset);
            }
            LifecycleEvent::Settle { round_number, .. } => {
                boundaries.settle(task_id, *round_number, end_offset);
            }
            _ => {}
        }
    }
    let Some(lifecycle) = lifecycle else {
        return true;
    };
    let facts = if matches!(event, LifecycleEvent::Settle { .. }) {
        pending_facts.take()
    } else {
        None
    };
    let (persisted, confirmed) = oneshot::channel();
    let signal = RoundSignal {
        event,
        observed_at_ms: protocol::now_ms(),
        end_offset,
        checkpoint,
        facts,
        persisted,
    };
    if lifecycle.send(signal).is_err() {
        tracing::warn!(task = %task_id, "lifecycle runtime is gone; state is unknown");
        return false;
    }
    if !matches!(
        tokio::time::timeout(PERSIST_BOUND, confirmed).await,
        Ok(Ok(()))
    ) {
        tracing::warn!(
            task = %task_id,
            "lifecycle persistence was not confirmed; no further native work is accepted"
        );
        return false;
    }
    true
}
