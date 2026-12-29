//! Ordered, checkpointed lifecycle reporting.
//!
//! The serialized driver publishes each observed transition on an unbounded channel. This
//! module consumes it **in order**, durably appends it to the Task's local lifecycle queue,
//! acknowledges the signal. The driver then wakes the control caller, so an acknowledgement is
//! never observed before its durable local checkpoint
//! (`worker-protocol.md#lifecycle-reporting`).
//!
//! Nothing here reads Activity. Optional Round text and Usage travel beside the signal and are
//! stored on the local Round for a separate report. Nothing here performs network I/O.

use std::sync::Arc;

use execution::LocalTaskRecord;
use protocol::LifecycleEvent;

use super::blocking;
use super::registry::TaskEntry;
use super::RuntimeCore;
use worker_sdk::reporting::ReportError;

/// How one flush ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flush {
    /// No unacknowledged report remains.
    Drained,
    /// The head report was accepted (or was an exact duplicate).
    Accepted,
    /// No connection; the queue stays durable.
    Offline,
    /// A retryable failure; the same report is replayed later.
    Deferred,
    /// The connection token was superseded; reconnect.
    Stale,
    /// The record is gone locally.
    NoTask,
}

impl RuntimeCore {
    /// Create a Task's lifecycle channel and start its checkpoint pump.
    ///
    /// The pump owns its own `Arc`, so the serialized driver can publish a transition without
    /// ever holding a lock a launch or reconciliation needs.
    pub(super) fn open_lifecycle(
        self: &Arc<Self>,
        entry: &Arc<TaskEntry>,
    ) -> execution::LifecycleSender {
        let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
        // The driver owns the sender for its lifetime; the pump marks the execution's
        // observations finished when that sender is dropped.
        entry.driver_started();
        let core = Arc::clone(self);
        let entry = Arc::clone(entry);
        let pump = tokio::spawn(async move {
            core.pump_lifecycle(Arc::clone(&entry), receiver).await;
            entry.driver_finished();
        });
        let mut tasks = self
            .lifecycle_tasks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        tasks.retain(|task| !task.is_finished());
        tasks.push(pump);
        sender
    }

    /// Consume driver signals in order: checkpoint each one durably, then acknowledge.
    ///
    /// A signal that cannot be persisted is **never** acknowledged: the sender is dropped, so
    /// the driver observes the lost confirmation and stops accepting native work. The pump
    /// stays alive so a later signal can still be checkpointed.
    async fn pump_lifecycle(
        self: Arc<Self>,
        entry: Arc<TaskEntry>,
        mut receiver: tokio::sync::mpsc::UnboundedReceiver<execution::RoundSignal>,
    ) {
        while let Some(signal) = receiver.recv().await {
            let execution::RoundSignal {
                event,
                observed_at_ms,
                end_offset,
                checkpoint,
                facts,
                persisted,
            } = signal;
            match self
                .checkpoint_signal(&entry, event, observed_at_ms, end_offset, checkpoint, facts)
                .await
            {
                Ok(()) => {
                    let _ = persisted.send(());
                }
                Err(error) => {
                    // Never fabricate a durable acknowledgement: dropping the sender makes the
                    // driver's wait fail, which is its cue to stop accepting native work.
                    tracing::warn!(%error, "lifecycle signal was not checkpointed");
                    drop(persisted);
                }
            }
        }
    }

    /// Durably record one lifecycle signal. Activity is not read, advanced, or stored here.
    ///
    /// A `Settle` for a Round the record already settled is dropped, so a recovery-synthesized
    /// settle can never duplicate a driver-observed one.
    async fn checkpoint_signal(
        &self,
        entry: &Arc<TaskEntry>,
        event: LifecycleEvent,
        observed_at_ms: i64,
        end_offset: u64,
        checkpoint: Option<execution::RecoveryCheckpoint>,
        facts: Option<execution::RoundFacts>,
    ) -> Result<(), String> {
        let task_id = entry.task_id();
        blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            if record.lifecycle_concluded() {
                return;
            }
            if !apply_round_event(
                record,
                &event,
                observed_at_ms,
                end_offset,
                checkpoint,
                facts.as_ref(),
            ) {
                return;
            }
            record.enqueue_driver_event(event, observed_at_ms);
        })
        .await
        .map_err(|error| error.to_string())?
        .ok_or_else(|| "missing Task during lifecycle checkpoint".to_owned())?;
        Ok(())
    }

    /// Submit the head of the durable lifecycle queue, if any.
    ///
    /// Only the head is ever in flight, so the Hub sees strictly increasing sequences. A
    /// receipt is validated against the head's Task and sequence before it is applied.
    pub(super) async fn flush_lifecycle(&self, task_id: &protocol::TaskId) -> Flush {
        if self.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
            return Flush::Deferred;
        }
        let Some(connection_id) = self.session.connection_id() else {
            return Flush::Offline;
        };
        let Some(record) = self.store.get(task_id) else {
            return Flush::NoTask;
        };
        let Some(report) = record.lifecycle.head() else {
            return Flush::Drained;
        };
        let seq = report.seq;
        let finish_slot =
            matches!(report.event, LifecycleEvent::Finish).then(|| record.slot_id.clone());
        match self
            .reporter
            .post_lifecycle(Some(&connection_id), task_id, report)
            .await
        {
            Ok(receipt) => {
                if receipt.task_id != *task_id || receipt.seq != seq {
                    tracing::warn!(
                        task = %task_id,
                        seq,
                        receipt_seq = receipt.seq,
                        "lifecycle receipt does not match the submitted report"
                    );
                    return Flush::Deferred;
                }
                let ack_task = task_id.clone();
                let saved = blocking::update_record(
                    Arc::clone(&self.store),
                    task_id.clone(),
                    move |record| {
                        match record.lifecycle.acknowledge(seq) {
                            Some(LifecycleEvent::Settle { round_number, .. }) => {
                                // The Hub closes the Round when Settle is accepted, so a
                                // pending Progress intent that could not be posted before
                                // that point can never be accepted. Retire the best-effort
                                // intent; the Hub keeps its last accepted snapshot.
                                if let Some(progress) = record
                                    .round_progress
                                    .iter_mut()
                                    .find(|progress| progress.round_number == round_number)
                                {
                                    if progress.pending.take().is_some() {
                                        tracing::warn!(
                                            task = %ack_task,
                                            round = round_number,
                                            "pending Progress was retired when the Round settled"
                                        );
                                    }
                                }
                            }
                            Some(LifecycleEvent::Finish) => {
                                record.mark_finish_acked();
                                record.terminal_at_ms.get_or_insert_with(crate::now_ms);
                            }
                            _ => {}
                        }
                    },
                )
                .await;
                match saved {
                    Ok(Some(_)) => {
                        if let Some(slot_id) = finish_slot {
                            self.clear_avoided_slot(&slot_id);
                        }
                        Flush::Accepted
                    }
                    Ok(None) => Flush::NoTask,
                    Err(error) => {
                        tracing::warn!(%task_id,%error,"lifecycle acknowledgement was not saved");
                        Flush::Deferred
                    }
                }
            }
            Err(ReportError::StaleWrite(_)) => {
                self.stale_write(&connection_id);
                Flush::Stale
            }
            Err(error) => {
                tracing::debug!(task = %task_id, seq, %error, "lifecycle report deferred");
                Flush::Deferred
            }
        }
    }
}

/// Apply a Begin/Settle event to the Task's local Round facts.
///
/// Returns `false` for a `Settle` whose Round is already settled, so the caller drops the
/// duplicate transition instead of appending a second end for one Round.
fn apply_round_event(
    record: &mut LocalTaskRecord,
    event: &LifecycleEvent,
    observed_at_ms: i64,
    end_offset: u64,
    checkpoint: Option<execution::RecoveryCheckpoint>,
    facts: Option<&execution::RoundFacts>,
) -> bool {
    match event {
        LifecycleEvent::Begin {
            round_number,
            request_id,
        } => {
            if let Some(request_id) = request_id {
                record.lifecycle.consume_round_start(request_id);
            }
            if record.rounds.iter().any(|r| r.number == *round_number) {
                return false;
            }
            record.rounds.push(execution::LocalRound {
                start_offset: Some(end_offset),
                request_id: request_id.clone(),
                ..execution::LocalRound::new(*round_number, observed_at_ms)
            });
            if checkpoint.is_some() {
                record.recovery_checkpoint = checkpoint;
            }
            true
        }
        LifecycleEvent::Settle { round_number, .. } => {
            let Some(round) = record
                .rounds
                .iter_mut()
                .find(|round| round.number == *round_number)
            else {
                return false;
            };
            if round.ended_at_ms.is_some() {
                return false;
            }
            round.ended_at_ms = Some(observed_at_ms);
            if round.start_offset.is_some() {
                round.end_offset = Some(end_offset);
            }
            if let Some(facts) = facts {
                if let Some(text) = facts.text.clone() {
                    round.result_text = Some(text);
                    round.result_pending = true;
                }
                if let Some(usage) = facts.usage {
                    round.usage = Some(usage);
                    round.usage_pending = true;
                }
            }
            if checkpoint.is_some() {
                record.recovery_checkpoint = checkpoint;
            }
            true
        }
        LifecycleEvent::Rejected {
            request_id: Some(request_id),
        } => {
            record.lifecycle.consume_round_start(request_id);
            true
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use execution::{LocalTaskRecord, RecoveryCheckpoint};
    use protocol::{ExecutorKind, RoundEndReason, SlotId, TaskId};
    use std::path::PathBuf;

    fn checkpoint(offset: u64) -> RecoveryCheckpoint {
        serde_json::from_value(serde_json::json!({
            "offset": offset,
            "codec": {"harness": "pi", "state": {"steeringLen": 0}},
        }))
        .unwrap()
    }

    #[test]
    fn round_boundaries_store_their_checkpoint_and_synthetic_events_preserve_it() {
        let mut record = LocalTaskRecord::new(
            TaskId::new("RDG7N6K4A9JR8K2S").unwrap(),
            SlotId::new("slot-1"),
            ExecutorKind::Pi,
            PathBuf::from("/tmp/checkpoint"),
        );
        let begin_checkpoint = checkpoint(12);
        assert!(apply_round_event(
            &mut record,
            &LifecycleEvent::Begin {
                round_number: 1,
                request_id: None,
            },
            1,
            12,
            Some(begin_checkpoint.clone()),
            None,
        ));
        assert_eq!(record.rounds[0].start_offset, Some(12));
        assert_eq!(record.recovery_checkpoint, Some(begin_checkpoint));

        let settle_checkpoint = checkpoint(24);
        assert!(apply_round_event(
            &mut record,
            &LifecycleEvent::Settle {
                round_number: 1,
                reason: RoundEndReason::Idle,
            },
            2,
            24,
            Some(settle_checkpoint.clone()),
            None,
        ));
        assert_eq!(record.rounds[0].end_offset, Some(24));
        assert_eq!(record.recovery_checkpoint, Some(settle_checkpoint.clone()));

        assert!(apply_round_event(
            &mut record,
            &LifecycleEvent::Begin {
                round_number: 2,
                request_id: None,
            },
            3,
            25,
            None,
            None,
        ));
        assert_eq!(record.rounds[1].start_offset, Some(25));
        assert_eq!(record.recovery_checkpoint, Some(settle_checkpoint));
    }
}
