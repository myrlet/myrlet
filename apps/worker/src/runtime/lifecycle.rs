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
use protocol::{
    ActivityItem, LifecycleEvent, ProgressFileDocument, ProgressReportRequest,
    RoundEndReason, Usage,
};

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
        let core = Arc::clone(self);
        let entry = Arc::clone(entry);
        tokio::spawn(async move { core.pump_lifecycle(entry, receiver).await });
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
                persisted,
            } = signal;
            match self
                .checkpoint_signal(&entry, event, observed_at_ms, end_offset)
                .await
            {
                Ok(()) => {
                    // Wake the serialized driver only after the durable write succeeded.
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
    ) -> Result<(), String> {
        let task_id = entry.task_id();
        // Drain the Activity tailer up to the driver's byte offset first, with no async store
        // lock and no network: the checkpoint below therefore covers exactly the bytes the
        // signal attributes.
        let observed = entry.with_activity(|tracker| {
            let _ = match &event {
                LifecycleEvent::Begin { round_number, .. } => {
                    tracker.begin_round(*round_number, end_offset);
                    tracker.poll_until(end_offset)
                }
                LifecycleEvent::Settle { round_number, .. } => {
                    let batch = tracker.poll_until(end_offset);
                    tracker.settle_round(*round_number, end_offset);
                    batch
                }
                _ => tracker.poll_until(end_offset),
            };
            ObservedEvent {
                checkpoint: tracker.checkpoint(),
                output: settle_output(&event, tracker),
                usage: settle_usage(&event, tracker),
                progress: None,
            }
        });
        // The Round-local Progress snapshot is read from the Round's own file, never from an
        // earlier Round, and only for a Settle.
        let progress = settle_progress(&event, &self.store, &task_id);
        let observed = observed.map(|mut observed| {
            observed.progress = progress;
            observed
        });
        let event_for_record = enrich_event(event, observed.as_ref());
        blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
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
                let saved = blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                    if matches!(record.lifecycle.acknowledge(seq), Some(LifecycleEvent::Finish)) {
                        record.mark_finish_acked();
                        record.terminal_at_ms.get_or_insert_with(crate::now_ms);
                    }
                }).await;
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
    progress: Option<ProgressFileDocument>,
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
fn settle_progress(
    event: &LifecycleEvent,
    store: &execution::TaskStore,
    task_id: &protocol::TaskId,
) -> Option<ProgressFileDocument> {
    let LifecycleEvent::Settle { round_number, .. } = event else {
        return None;
    };
    let record = store.get(task_id)?;
    let path = record.round_progress_path(*round_number);
    match execution::read_local_progress(&path) {
        execution::LocalProgress::Report(snapshot) => Some(snapshot.document),
        _ => None,
    }
}

/// Enrich a Settle with the observed output, usage, and Progress before it is stored.
fn enrich_event(event: LifecycleEvent, observed: Option<&ObservedEvent>) -> LifecycleEvent {
    let Some(observed) = observed else {
        return event;
    };
    match event {
        LifecycleEvent::Settle {
            round_number,
            reason,
            output,
            usage,
            progress,
        } => {
            let observed_output = output.or_else(|| observed.output.clone().map(Box::new));
            let observed_usage = usage.or(observed.usage);
            let observed_progress = progress.or_else(|| {
                observed
                    .progress
                    .clone()
                    .map(|report| ProgressReportRequest {
                        round_number,
                        observed_at_ms: crate::now_ms(),
                        report,
                    })
            });
            LifecycleEvent::Settle {
                round_number,
                reason,
                output: observed_output,
                usage: observed_usage,
                progress: observed_progress,
            }
        }
        other => other,
    }
}

/// Keep the larger of two Activity checkpoints so a concurrently persisted upload can never
/// erase a Round span or assistant item the lifecycle pump already recorded.
pub(super) fn merge_activity(
    stored: &mut execution::ActivityCheckpoint,
    incoming: execution::ActivityCheckpoint,
) {
    stored.offset = stored.offset.max(incoming.offset);
    stored.safe_offset = stored.safe_offset.max(incoming.safe_offset);
    stored.next_seq = stored.next_seq.max(incoming.next_seq);
    if stored.facts != incoming.facts {
        stored.facts = incoming.facts;
    }
    merge_rounds(&mut stored.rounds, incoming.rounds);
    merge_assistants(&mut stored.latest_assistant, incoming.latest_assistant);
    merge_usage(&mut stored.usage_at_begin, incoming.usage_at_begin);
    if stored.open_round.is_none() {
        stored.open_round = incoming.open_round;
    }
}

fn merge_rounds(stored: &mut Vec<execution::RoundSpan>, incoming: Vec<execution::RoundSpan>) {
    for round in incoming {
        match stored.iter_mut().find(|r| r.number == round.number) {
            Some(existing) => {
                existing.start_offset = existing.start_offset.min(round.start_offset);
                existing.end_offset = match (existing.end_offset, round.end_offset) {
                    (Some(a), Some(b)) => Some(a.max(b)),
                    (None, b) => b,
                    (a, None) => a,
                };
            }
            None => stored.push(round),
        }
    }
    stored.sort_by_key(|round| round.number);
}

fn merge_assistants(
    stored: &mut Vec<execution::RoundAssistant>,
    incoming: Vec<execution::RoundAssistant>,
) {
    for entry in incoming {
        match stored
            .iter_mut()
            .find(|r| r.round_number == entry.round_number)
        {
            Some(existing) => {
                if entry.item.seq >= existing.item.seq {
                    *existing = entry;
                }
            }
            None => stored.push(entry),
        }
    }
}

fn merge_usage(
    stored: &mut Vec<execution::RoundUsage>,
    incoming: Vec<execution::RoundUsage>,
) {
    for entry in incoming {
        if !stored
            .iter()
            .any(|r| r.round_number == entry.round_number)
        {
            stored.push(entry);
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

/// The real final output of a non-Harness execution: its complete captured stdout, trimmed and
/// bounded by the existing Activity text bound. A plain process has no native message stream,
/// so its whole real output is the evidence — never a fabricated assistant message and never
/// just the last line. `None` when the process wrote nothing meaningful.
pub(super) fn process_final_output(events: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(events);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(execution::bounded_output(trimmed.to_owned()))
}

/// A `Settle` for an open Round whose driver never published one (crash, restart, plain
/// process end). Explicit settlement always precedes Finish.
pub(super) fn synthesized_settle(
    round_number: u32,
    reason: RoundEndReason,
    output: Option<Box<ActivityItem>>,
    usage: Option<Usage>,
) -> LifecycleEvent {
    LifecycleEvent::Settle {
        round_number,
        reason,
        output,
        usage,
        progress: None,
    }
}
