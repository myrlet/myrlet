//! Ordered, checkpointed lifecycle reporting.
//!
//! The serialized driver publishes each observed transition on an unbounded channel. This
//! module consumes it **in order**, durably appends it to the Task's local lifecycle queue,
//! drains the Activity tailer exactly up to the signal's byte offset, and only then
//! acknowledges the signal. The driver then wakes the control caller, so an acknowledgement is
//! never observed before its durable local checkpoint
//! (`worker-protocol.md#lifecycle-reporting`).
//!
//! **Settlement is enriched from observed evidence, never invented.** A `Settle` is written
//! with the Round's real latest complete assistant item (attributed by its byte offset, never a
//! fabricated `seq 0`), the Round's attributable usage, and its latest Round-local Progress
//! snapshot. Nothing here performs network I/O; Hub submission is the separate flush below,
//! which the report loop runs only after the local checkpoint exists.

use std::sync::Arc;

use execution::LocalTaskRecord;
use protocol::{ActivityItem, LifecycleEvent, ProgressReportRequest, Usage};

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
        tokio::spawn(async move {
            core.pump_lifecycle(Arc::clone(&entry), receiver).await;
            entry.driver_finished();
        });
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
                processed,
                persisted,
            } = signal;
            match self
                .checkpoint_signal(&entry, event, observed_at_ms, end_offset, processed)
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

    /// Durably record one signal and advance the tailer boundary it names.
    ///
    /// A `Settle` for a Round the record already settled is dropped, so a recovery-synthesized
    /// settle can never duplicate a driver-observed one. A `Begin`/`Settle` records the Round's
    /// observed facts.
    async fn checkpoint_signal(
        &self,
        entry: &Arc<TaskEntry>,
        event: LifecycleEvent,
        observed_at_ms: i64,
        end_offset: u64,
        processed: Arc<std::sync::atomic::AtomicU64>,
    ) -> Result<(), String> {
        let task_id = entry.task_id();
        // Drain the Activity tailer up to the driver's byte offset first, with no async store
        // lock and no network: the checkpoint below therefore covers exactly the bytes the
        // signal attributes.
        let observed = entry.with_activity(|tracker| {
            // A boundary is authoritative even when its bytes cannot be read. Only the
            // optional evidence (final output, Usage) depends on reaching it, so a short,
            // unreadable, or blocked stream can never stall settlement or substitute an
            // earlier message for the Round Result.
            let reached = match &event {
                LifecycleEvent::Begin { round_number, .. } => {
                    // Consume any prelude outside the new Round before resetting counters.
                    tracker.poll_until(end_offset);
                    tracker.begin_round(*round_number, end_offset, processed);
                    true
                }
                LifecycleEvent::Settle { round_number, .. } => {
                    let reached = tracker.poll_until(end_offset);
                    tracker.settle_round(*round_number, end_offset);
                    reached
                }
                _ => {
                    tracker.poll_until(end_offset);
                    true
                }
            };
            ObservedEvent {
                checkpoint: tracker.checkpoint(),
                output: reached.then(|| settle_output(&event, tracker)).flatten(),
                usage: reached.then(|| settle_usage(&event, tracker)).flatten(),
            }
        });
        blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            let mut event_for_record = event;
            if let LifecycleEvent::Settle {
                round_number,
                progress,
                output,
                usage,
                ..
            } = &mut event_for_record
            {
                *progress = settle_progress(record, *round_number);
                if let Some(evidence) = &observed {
                    *output = evidence.output.clone().map(Box::new);
                    *usage = evidence.usage;
                }
            }
            if record.lifecycle_concluded() {
                // Handling has already been concluded. Late telemetry may still extend the
                // observed bytes, but no Round transition may be appended after Finish.
                if let Some(observed) = observed.as_ref() {
                    merge_activity(&mut record.activity, observed.checkpoint.clone());
                }
                return;
            }
            if !apply_round_event(record, &event_for_record, observed_at_ms) {
                // A settle for an already settled Round: keep the byte boundary but drop the
                // duplicate transition.
                if let Some(observed) = observed.as_ref() {
                    merge_activity(&mut record.activity, observed.checkpoint.clone());
                }
                return;
            }
            record.lifecycle.enqueue(event_for_record, observed_at_ms);
            if let Some(observed) = observed.as_ref() {
                merge_activity(&mut record.activity, observed.checkpoint.clone());
            }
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
        match self
            .reporter
            .post_lifecycle(&connection_id, task_id, report)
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
                let saved = blocking::update_record(
                    Arc::clone(&self.store),
                    task_id.clone(),
                    move |record| {
                        if matches!(
                            record.lifecycle.acknowledge(seq),
                            Some(LifecycleEvent::Finish)
                        ) {
                            record.mark_finish_acked();
                            record.terminal_at_ms.get_or_insert_with(crate::now_ms);
                        }
                    },
                )
                .await;
                match saved {
                    Ok(Some(_)) => Flush::Accepted,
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

/// The evidence captured at one serialized boundary, before the store lock is taken.
#[derive(Debug, Default)]
struct ObservedEvent {
    checkpoint: execution::ActivityCheckpoint,
    output: Option<ActivityItem>,
    usage: Option<Usage>,
}

/// The real latest complete assistant item of the settling Round, if any.
fn settle_output(
    event: &LifecycleEvent,
    tracker: &super::activity::ActivityTracker,
) -> Option<ActivityItem> {
    let LifecycleEvent::Settle { round_number, .. } = event else {
        return None;
    };
    tracker.latest_assistant(*round_number)
}

/// The usage attributable to the settling Round.
fn settle_usage(
    event: &LifecycleEvent,
    tracker: &super::activity::ActivityTracker,
) -> Option<Usage> {
    let LifecycleEvent::Settle { round_number, .. } = event else {
        return None;
    };
    tracker.round_usage(*round_number)
}

/// The latest Round-local Progress snapshot, read from that Round's own file.
///
/// Only the named Round's file is read; a missing or invalid file yields no snapshot rather
/// than falling back to a previous Round's value.
pub(super) fn settle_progress(
    record: &LocalTaskRecord,
    round_number: u32,
) -> Option<ProgressReportRequest> {
    let state = record.round_progress(round_number);
    let pending = state.and_then(|state| state.pending.as_ref());
    let execution::LocalProgress::Report(snapshot) =
        execution::read_local_progress(&record.round_progress_path(round_number))
    else {
        return pending.map(|intent| intent.report());
    };
    let stamp = super::intent::next_stamp(
        state.and_then(|s| s.last_observed_ms),
        pending.map(|p| p.observed_at_ms),
    )?;
    Some(ProgressReportRequest {
        round_number,
        observed_at_ms: stamp,
        report: snapshot.document,
    })
}

/// The tailer owns one monotonically advancing checkpoint. An older upload must never
/// overwrite a later boundary at the same byte offset, including an empty Round.
pub(super) fn merge_activity(
    stored: &mut execution::ActivityCheckpoint,
    incoming: execution::ActivityCheckpoint,
) {
    let position = |c: &execution::ActivityCheckpoint| {
        (c.rounds.len(), c.open_round.is_none(), c.offset, c.next_seq)
    };
    if position(&incoming) >= position(stored) {
        *stored = incoming;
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
) -> bool {
    match event {
        LifecycleEvent::Begin {
            round_number,
            request_id,
        } => {
            if !record.rounds.iter().any(|r| r.number == *round_number) {
                record.rounds.push(execution::LocalRound {
                    number: *round_number,
                    started_at_ms: observed_at_ms,
                    ended_at_ms: None,
                    request_id: request_id.clone(),
                    output_seq: None,
                    usage: None,
                });
            }
            true
        }
        LifecycleEvent::Settle {
            round_number,
            usage,
            output,
            ..
        } => {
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
            record
                .round_progress
                .retain(|state| state.round_number != *round_number);
            round.ended_at_ms = Some(observed_at_ms);
            round.usage = *usage;
            if let Some(item) = output {
                round.output_seq = Some(item.seq);
            }
            true
        }
        _ => true,
    }
}
