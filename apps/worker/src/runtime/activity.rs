//! In-memory Activity state for the Tasks this process is handling.
//!
//! Buffer one bounded observation window. Failed observations can be lost. Restart uses the
//! saved offset and facts without re-parsing prior output.
//!
//! Items start at `seq 0` in emission order. The synthetic startup prompt is not an Activity
//! item: the submitted Task prompt lives on the Task and the exact raw stdout lives in the
//! Task archive. Activity carries an optional Task-local Round attribution bound from the
//! serialized driver's immutable boundary collectors at first observation; it never asks
//! which Round is open during parsing or upload. There is no Summary upload: the canonical
//! final output of a Round travels on its settle lifecycle report.
//!
//! The tracker is split by responsibility: [`batching`] bounds encoded item sizes and builds
//! upload prefixes, while this module owns the per-Task lifecycle state and settlement.

use std::path::PathBuf;

use execution::ActivityCheckpoint;
use execution::ActivityTailer;
use execution::LocalTaskRecord;
use execution::RunFacts;
use protocol::{ActivityItem, ActivityUploadRequest, RunRecord};

mod batching;
#[cfg(test)]
mod outcome_tests;
#[cfg(test)]
mod tests;

use batching::{bound_observation, envelope_bytes, fit_envelope, split_prefix};

/// One bounded upload: the encoded request and the checkpoint to persist once the whole queue
/// is drained.
pub(crate) struct ActivityUpload {
    pub(crate) request: ActivityUploadRequest,
    /// Number of queued items this upload covers.
    pub(crate) covered: usize,
    /// Present only when this batch drains the queue, so it may become durable.
    pub(crate) checkpoint: Option<ActivityCheckpoint>,
}

/// The bounded observation window that refused an Activity batch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ObservationLimit {
    pub(crate) items: usize,
    pub(crate) bytes: usize,
    pub(crate) limit_bytes: usize,
}

/// How the Hub settled one bounded Activity upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ActivityDisposition {
    /// The Hub accepted the payload.
    Accepted,
    /// The Hub permanently rejected the payload; retrying it cannot succeed.
    Rejected,
}

/// Activity state for one Task.
pub(crate) struct ActivityTracker {
    tailer: ActivityTailer,
    events_path: PathBuf,
    /// Parsed items not yet accepted by the Hub.
    queue: Vec<ActivityItem>,
    /// Last bounded run accepted or permanently refused on its own.
    last_run: Option<RunRecord>,
    /// The stream was finalized (unpaired calls marked `incomplete`).
    finalized: bool,
    /// No final payload remains to send, including after a permanent refusal.
    final_payload_settled: bool,
    /// One observation exceeded the bounded window; further Activity is refused so no
    /// checkpoint can advance past the unrecorded bytes.
    abandoned: bool,
}

impl ActivityTracker {
    /// Seed an empty timeline; parsing assigns `seq` from zero in emission order.
    pub(crate) fn new(tailer: ActivityTailer, events_path: PathBuf) -> Self {
        Self {
            tailer,
            events_path,
            queue: Vec::new(),
            last_run: None,
            finalized: false,
            final_payload_settled: false,
            abandoned: false,
        }
    }

    /// Parse new complete lines, or finalize the stream once handling has ended.
    pub(crate) fn refresh(&mut self, finish: bool) -> Option<ObservationLimit> {
        if self.abandoned || !self.queue.is_empty() || self.finalized {
            return None;
        }
        let prior = self.tailer.checkpoint();
        let batch = if finish {
            self.tailer.finish(&self.events_path)
        } else {
            self.tailer.poll(&self.events_path)
        };
        let items = match bound_observation(batch.items) {
            Ok(items) => items,
            Err(limit) => {
                // The observation as a whole exceeded the bounded window. Drop it explicitly
                // and restore the prior parser cursor so no checkpoint can advance past the
                // bytes whose items were not queued. Activity is observational telemetry;
                // lifecycle, run-outcome settlement and the raw archive stay independent.
                self.tailer.rewind_to(prior);
                self.abandoned = true;
                return Some(limit);
            }
        };
        self.queue = items;
        self.finalized = batch.ended;
        None
    }

    /// The next bounded upload: an ordered queue prefix whose encoded request fits
    /// `max_bytes`, plus the checkpoint to persist once the queue drains. `None` when there
    /// is nothing left to send.
    ///
    /// The optional run record is part of the same request, so it is bounded too, and the
    /// envelope always leaves room for at least one item. A permanently oversized POST would
    /// otherwise 413 forever and block Finish.
    pub(crate) fn take_batch(
        &self,
        run: Option<RunRecord>,
        max_bytes: usize,
    ) -> Option<ActivityUpload> {
        if self.abandoned {
            return None;
        }
        let run_only = self.queue.is_empty();
        // Skip serialization for ordinary idle polls.
        if run_only && (run.is_none() || (!self.finalized && self.last_run == run)) {
            return None;
        }
        let run = fit_envelope(run, max_bytes);
        // A large raw identifier may have been replaced while fitting. Compare the actual
        // bounded run with the last settled one so the same idle poll is not repeated.
        if run_only && !self.finalized && run.as_ref() == self.last_run.as_ref() {
            return None;
        }
        let envelope = envelope_bytes(run.as_ref());
        let (covered, items) = split_prefix(&self.queue, envelope, max_bytes);
        let drained = covered == self.queue.len();
        Some(ActivityUpload {
            request: ActivityUploadRequest { run, items },
            covered,
            checkpoint: drained.then(|| self.tailer.checkpoint()),
        })
    }

    /// Settle the upload covering `covered` queued items: drop exactly that prefix. The
    /// persisted checkpoint is the caller's decision, made only when `drained`.
    ///
    /// A rejected item says nothing about whether a run-only request would succeed. Drop the
    /// rejected data, then offer the run on its own. A permanent rejection of that exact
    /// run-only payload also stops retries.
    pub(crate) fn settle(
        &mut self,
        disposition: ActivityDisposition,
        covered: usize,
        run: Option<RunRecord>,
        final_payload: bool,
    ) {
        let run_only = covered == 0;
        let run_settled = disposition == ActivityDisposition::Accepted || run_only;
        if run_settled {
            self.last_run = run;
        }
        self.queue.drain(..covered);
        self.final_payload_settled =
            final_payload && self.finalized && self.queue.is_empty() && run_settled;
    }

    /// Empty items alone do not settle a pending final run. An abandoned observation is
    /// also terminal telemetry with nothing left to upload or checkpoint.
    pub(crate) fn is_drained(&self) -> bool {
        self.abandoned || self.final_payload_settled
    }

    /// Completed tool-call counters for closed Rounds whose observed byte range has been
    /// fully parsed. An abandoned observation reports no metrics.
    pub(crate) fn settled_tool_metrics(&mut self) -> Vec<(u32, execution::RoundToolMetrics)> {
        if self.abandoned {
            return Vec::new();
        }
        self.tailer.settled_tool_metrics()
    }

    pub(crate) fn facts(&self) -> &RunFacts {
        self.tailer.facts()
    }

    /// The Task's one run record, built only from locally observed times persisted in
    /// `task.json`. Usage is not part of the run record: it belongs to the Round settle.
    pub(crate) fn run_record(&self, record: &LocalTaskRecord) -> RunRecord {
        let facts = self.facts();
        let cancelled = record
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.state == protocol::CancelState::Confirmed);
        // A Finish acknowledgment proves handling already ended; the observed outcome must
        // survive a final Activity upload that is retried after the ACK.
        let handling_ended = record.finish_pending() || record.finish_acked();
        let end_outcome = if handling_ended && self.finalized {
            match facts.end_outcome {
                Some(protocol::RunEndOutcome::Completed) if cancelled => None,
                outcome => outcome,
            }
        } else {
            None
        };
        RunRecord {
            executor_kind: record.executor_kind,
            model: facts.model.clone(),
            session_id: facts.session_id.clone(),
            started_at_ms: record.started_at_ms,
            ended_at_ms: record.ended_at_ms,
            end_outcome,
        }
    }
}
