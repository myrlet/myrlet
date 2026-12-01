//! In-memory Activity state for the Tasks this process is handling.
//!
//! Parsing is incremental and the queue is only cleared once the Hub accepts an upload, so
//! a failed or stale upload is retried verbatim: `(taskId, seq)` upserts make that safe.
//! The persisted `activity_offset` is the offset the Hub accepted, so a restart re-parses
//! anything that was never acknowledged.
//!
//! `seq 0` is always the exact startup prompt the Worker passed, seeded before the first
//! poll, so message and tool-call items follow it in emission order.

use std::path::PathBuf;

use myrlet_protocol::activity::{ActivityItem, ActivityKind, RunRecord, Usage};
use myrlet_protocol::inventory::ExecutorKind;
use myrlet_worker::activity::tail::ActivityCheckpoint;
use myrlet_worker::activity::RunFacts;
use myrlet_worker::ActivityTailer;
use myrlet_worker::LocalTaskRecord;

/// Activity state for one Task.
pub(crate) struct ActivityTracker {
    tailer: ActivityTailer,
    events_path: PathBuf,
    /// Parsed items not yet accepted by the Hub.
    queue: Vec<ActivityItem>,
    /// Latest Summary text observed.
    summary: Option<String>,
    /// The stream was finalized (Summary emitted, unpaired calls marked `unknown`).
    finalized: bool,
    /// The finalized run record and Summary payload were accepted by the Hub.
    final_payload_acked: bool,
}

impl ActivityTracker {
    /// Seed the timeline with `seq 0`: the exact startup prompt the Worker passed.
    pub(crate) fn new(
        tailer: ActivityTailer,
        events_path: PathBuf,
        startup_prompt: String,
    ) -> Self {
        let prompt = ActivityItem {
            seq: 0,
            kind: ActivityKind::Prompt,
            text: Some(startup_prompt),
            name: None,
            input: None,
            output: None,
            is_error: None,
            status: None,
        };
        Self {
            tailer,
            events_path,
            queue: vec![prompt],
            summary: None,
            finalized: false,
            final_payload_acked: false,
        }
    }

    /// Parse new complete lines, or finalize the stream once handling has ended.
    pub(crate) fn refresh(&mut self, finish: bool) {
        let batch = if finish && !self.finalized {
            self.finalized = true;
            self.tailer.finish(&self.events_path)
        } else if self.finalized {
            return;
        } else {
            self.tailer.poll(&self.events_path)
        };
        self.queue.extend(batch.items);
        if let Some(summary) = batch.summary {
            self.summary = Some(summary);
        }
    }

    /// Everything to upload now: the queued items, the latest Summary, and the checkpoint
    /// that becomes durable once the Hub accepts them.
    pub(crate) fn take(&self) -> (Vec<ActivityItem>, Option<String>, ActivityCheckpoint) {
        (
            self.queue.clone(),
            self.summary.clone(),
            self.tailer.checkpoint(),
        )
    }

    /// The Hub accepted an upload of the current queue: drop it and advance the offset.
    pub(crate) fn acknowledged(&mut self, final_payload: bool) {
        self.queue.clear();
        if final_payload {
            self.final_payload_acked = true;
        }
    }

    /// Whether the stream is finalized, no items remain, and the final run/summary payload was
    /// accepted. Queue emptiness alone is not enough: a run record with `endedAtMs` or a final
    /// Summary may be the only remaining payload.
    pub(crate) fn is_drained(&self) -> bool {
        self.finalized && self.queue.is_empty() && self.final_payload_acked
    }

    pub(crate) fn facts(&self) -> &RunFacts {
        self.tailer.facts()
    }

    /// The Task's one run record, for a Harness Executor; `None` for the plain process kind.
    pub(crate) fn run_record(
        &self,
        record: &LocalTaskRecord,
        started_at_ms: Option<i64>,
    ) -> Option<RunRecord> {
        if !matches!(
            record.executor_kind,
            ExecutorKind::Claude | ExecutorKind::Codex | ExecutorKind::Pi
        ) {
            return None;
        }
        let facts = self.facts();
        Some(RunRecord {
            executor_kind: record.executor_kind,
            model: facts.model.clone(),
            session_id: facts.session_id.clone(),
            started_at_ms,
            ended_at_ms: record.finish_pending.then(crate::now_ms),
            usage: Some(Usage {
                input_tokens: facts.usage.input_tokens,
                output_tokens: facts.usage.output_tokens,
                cache_read_tokens: facts.usage.cache_read_tokens,
                cache_write_tokens: facts.usage.cache_write_tokens,
                reasoning_tokens: facts.usage.reasoning_tokens,
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_empty_item_queue_does_not_prove_the_final_payload_was_acknowledged() {
        let mut tracker = ActivityTracker::new(
            ActivityTailer::new(
                myrlet_worker::HarnessKind::Claude,
                ActivityCheckpoint::fresh(),
            ),
            std::path::PathBuf::from("/tmp/nonexistent-events.jsonl"),
            "startup prompt".to_owned(),
        );

        // A non-final acknowledgement drains the prompt but must not settle the final run.
        tracker.acknowledged(false);
        assert!(tracker.queue.is_empty());
        assert!(!tracker.is_drained());

        tracker.refresh(true);
        assert!(tracker.queue.is_empty());
        assert!(
            !tracker.is_drained(),
            "the finalized run/summary payload still needs acknowledgement"
        );

        tracker.acknowledged(true);
        assert!(tracker.is_drained());
    }
}
