//! In-memory Activity state for the Tasks this process is handling.
//!
//! The queue advances on acceptance or explicit permanent rejection. A transient
//! failure leaves the batch pending. Restart replays the unsettled suffix using
//! idempotent `(taskId, seq)` upserts.
//!
//! Uploads are bounded by the encoded request size: the Hub caps request bodies at 2 MiB, so
//! one backlog is drained as an ordered prefix rather than one oversized POST. The checkpoint
//! advances only once the queue is fully drained; a partially drained batch is acknowledged
//! in memory only, so a restart re-parses from the last accepted offset and re-upserts the
//! already-uploaded `seq`s idempotently.
//!
//! Items start at `seq 0` in emission order. The synthetic startup prompt is not an Activity
//! item: the submitted Task prompt lives on the Task and the exact raw stdout lives in the
//! Task archive.

use std::path::PathBuf;

use execution::ActivityCheckpoint;
use execution::ActivityTailer;
use execution::LocalTaskRecord;
use execution::RunEndOutcome;
use execution::RunFacts;
use protocol::{ActivityItem, ActivityUploadRequest, RunRecord};

/// One bounded upload: the encoded request and the checkpoint to persist once the whole queue
/// is drained.
pub(crate) struct ActivityUpload {
    pub(crate) request: ActivityUploadRequest,
    /// Number of queued items this upload covers.
    pub(crate) covered: usize,
    /// Present only when this batch drains the queue, so it may become durable.
    pub(crate) checkpoint: Option<ActivityCheckpoint>,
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
    /// Latest Summary text observed.
    summary: Option<String>,
    /// Last bounded run accepted or permanently refused on its own.
    last_run: Option<RunRecord>,
    /// The stream was finalized (Summary emitted, unpaired calls marked `incomplete`).
    finalized: bool,
    /// No final payload remains to send, including after a permanent refusal.
    final_payload_settled: bool,
}

impl ActivityTracker {
    /// Seed an empty timeline; parsing assigns `seq` from zero in emission order.
    pub(crate) fn new(tailer: ActivityTailer, events_path: PathBuf) -> Self {
        Self {
            tailer,
            events_path,
            queue: Vec::new(),
            summary: None,
            last_run: None,
            finalized: false,
            final_payload_settled: false,
        }
    }

    /// Parse new complete lines, or finalize the stream once handling has ended.
    pub(crate) fn refresh(&mut self, finish: bool) {
        let batch = if finish && !self.finalized {
            self.tailer.finish(&self.events_path)
        } else if self.finalized {
            return;
        } else {
            self.tailer.poll(&self.events_path)
        };
        self.finalized = batch.ended;
        self.queue.extend(batch.items);
        if let Some(summary) = batch.summary {
            self.summary = Some(summary);
        }
    }

    /// The next bounded upload: an ordered queue prefix whose encoded request fits
    /// `max_bytes`, the latest Summary, and the checkpoint to persist once the queue drains.
    /// `None` when there is nothing left to send.
    ///
    /// The optional run record and Summary are part of the same request, so they are bounded
    /// too: a Summary that alone would exceed the budget is replaced by a deterministic note,
    /// and the envelope always leaves room for at least one item. A permanently oversized
    /// POST would otherwise 413 forever and block Finish.
    pub(crate) fn take_batch(
        &self,
        run: Option<RunRecord>,
        max_bytes: usize,
    ) -> Option<ActivityUpload> {
        if self.tailer.replay_pending() {
            return None;
        }
        let run_only = self.queue.is_empty() && self.summary.is_none();
        // Skip serialization for ordinary idle polls.
        if run_only && (run.is_none() || (!self.finalized && self.last_run == run)) {
            return None;
        }
        let (run, summary) = fit_envelope(run, self.summary.clone(), max_bytes);
        // A large raw identifier may have been replaced while fitting. Compare the actual
        // bounded run with the last settled one so the same idle poll is not repeated.
        if run_only && !self.finalized && run.as_ref() == self.last_run.as_ref() {
            return None;
        }
        let envelope = envelope_bytes(run.as_ref(), summary.as_deref());
        let (covered, items) = split_prefix(&self.queue, envelope, max_bytes);
        let drained = covered == self.queue.len();
        Some(ActivityUpload {
            request: ActivityUploadRequest {
                run,
                items,
                summary,
            },
            covered,
            checkpoint: drained.then(|| self.tailer.checkpoint()),
        })
    }

    /// Settle the upload covering `covered` queued items: drop exactly that prefix. The
    /// persisted checkpoint is the caller's decision, made only when `drained`.
    ///
    /// A rejected item or Summary says nothing about whether a run-only request
    /// would succeed. Drop the rejected data, then offer the run on its own.
    /// A permanent rejection of that exact run-only payload also stops retries.
    pub(crate) fn settle(
        &mut self,
        disposition: ActivityDisposition,
        covered: usize,
        run: Option<RunRecord>,
        final_payload: bool,
    ) {
        let run_only = covered == 0 && self.summary.is_none();
        let run_settled = disposition == ActivityDisposition::Accepted || run_only;
        if run_settled {
            self.last_run = run;
        }
        self.summary = None;
        self.queue.drain(..covered);
        self.final_payload_settled =
            final_payload && self.finalized && self.queue.is_empty() && run_settled;
    }

    /// Empty items alone do not settle a pending final run or Summary.
    pub(crate) fn is_drained(&self) -> bool {
        self.finalized && self.queue.is_empty() && self.final_payload_settled
    }

    pub(crate) fn facts(&self) -> &RunFacts {
        self.tailer.facts()
    }

    /// The Task's one run record, built only from the locally observed times persisted in
    /// `task.json`: `startedAtMs` is the recorded spawn stamp and `endedAtMs` the moment the
    /// Worker observed handling end — never the time an upload attempt happens to run, so a
    /// retried or post-restart upload still reports the real run window.
    ///
    /// The normalized end outcome is the adapter parser's observation of the final native
    /// turn. Wait for both handling end and the last complete read. An unread suffix
    /// can still contain a later turn. A **confirmed** Myrlet cancellation suppresses `completed` — the
    /// control plane ended the execution, so an ordinary ending is not a truthful
    /// observation — while a native `failed` or `interrupted` already observed stays
    /// conclusive. A cancellation the Worker could not confirm did not provably end the
    /// execution, so it leaves the native observation intact.
    pub(crate) fn run_record(&self, record: &LocalTaskRecord) -> RunRecord {
        let facts = self.facts();
        let cancelled = record
            .cancel
            .as_ref()
            .is_some_and(|cancel| cancel.state == protocol::CancelState::Confirmed);
        let end_outcome = if record.finish_pending() && self.finalized {
            match facts.end_outcome {
                Some(RunEndOutcome::Completed) if cancelled => None,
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
            usage: Some(facts.usage),
        }
    }
}

/// Exact encoded size of the whole request with an empty `items` array. Adding an item then
/// costs its own encoding plus one comma for every item after the first.
fn envelope_bytes(run: Option<&RunRecord>, summary: Option<&str>) -> usize {
    serde_json::to_vec(&ActivityUploadRequest {
        run: run.cloned(),
        items: Vec::new(),
        summary: summary.map(str::to_owned),
    })
    .map_or(usize::MAX / 4, |bytes| bytes.len())
}

/// Room the envelope must leave for at least one item (a placeholder is far smaller). Without
/// this, a Summary that fills the request budget would leave no room for any record.
const MIN_ITEM_HEADROOM: usize = 4 * 1024;

/// Bound the non-item payload so the whole request can never exceed `max_bytes`.
///
/// A Summary or `run` identifier larger than the budget is replaced by a deterministic note
/// stating its encoded size, exactly like an individually oversized Activity record. The
/// values stay explicit and diagnosable instead of producing a request the Hub rejects forever.
fn fit_envelope(
    run: Option<RunRecord>,
    summary: Option<String>,
    max_bytes: usize,
) -> (Option<RunRecord>, Option<String>) {
    let budget = max_bytes.saturating_sub(MIN_ITEM_HEADROOM);
    if envelope_bytes(run.as_ref(), summary.as_deref()) <= budget {
        return (run, summary);
    }

    // Degrade the Summary first: it is the largest optional field and least structured.
    let summary = summary.map(|text| bounded_note("summary", text.len()));
    if envelope_bytes(run.as_ref(), summary.as_deref()) <= budget {
        tracing::warn!(
            "Activity Summary exceeds the upload budget; uploading a deterministic placeholder"
        );
        return (run, summary);
    }

    // Then the run record's free-form identifiers; timestamps and usage are small integers.
    let mut run = run;
    if let Some(record) = &mut run {
        record.model = record
            .model
            .take()
            .map(|text| bounded_note("model", text.len()));
        record.session_id = record
            .session_id
            .take()
            .map(|text| bounded_note("sessionId", text.len()));
    }
    if envelope_bytes(run.as_ref(), summary.as_deref()) <= budget {
        tracing::warn!(
            "Activity run record exceeds the upload budget; uploading bounded identifiers"
        );
        return (run, summary);
    }

    // Last resort: the run record is optional Activity metadata. Dropping it keeps the
    // timeline and Finish flowing; the omission is logged.
    tracing::warn!(
        "Activity run record cannot fit the upload budget; omitting it from this upload"
    );
    (None, summary)
}

/// A short deterministic note recording an omitted field and its original encoded size.
fn bounded_note(field: &str, bytes: usize) -> String {
    format!("[{field} omitted by Worker: {bytes} bytes exceeds the 2 MiB upload limit]")
}

/// The exact wire size of one item, or a large sentinel when it cannot be encoded.
fn item_wire_len(item: &ActivityItem) -> usize {
    serde_json::to_vec(item).map_or(usize::MAX / 4, |bytes| bytes.len())
}

/// Split the ordered queue into the longest prefix whose encoded request stays within
/// `max_bytes`. A single record that alone cannot fit is replaced in place by one deterministic
/// placeholder for the same `seq`, so progress is guaranteed and nothing is silently lost.
fn split_prefix(
    items: &[ActivityItem],
    envelope_bytes: usize,
    max_bytes: usize,
) -> (usize, Vec<ActivityItem>) {
    let mut batch = Vec::new();
    let mut used = envelope_bytes;
    for (index, item) in items.iter().enumerate() {
        let separator = usize::from(!batch.is_empty());
        let size = item_wire_len(item);
        if used.saturating_add(separator).saturating_add(size) <= max_bytes {
            used = used.saturating_add(separator).saturating_add(size);
            batch.push(item.clone());
            continue;
        }
        if !batch.is_empty() {
            return (index, batch);
        }
        // The first item does not fit — either the record itself exceeds the budget or the
        // required run/summary envelope pushes the request over. Upload one deterministic
        // placeholder for its `seq` instead, so the request always stays within the Hub's
        // body bound while progress is guaranteed and the omission stays visible.
        tracing::warn!(
            seq = item.seq,
            bytes = size,
            limit = max_bytes,
            "Activity record does not fit the upload budget; uploading a deterministic placeholder"
        );
        let placeholder = oversized_placeholder(item, size);
        used = used.saturating_add(item_wire_len(&placeholder));
        batch.push(placeholder);
    }
    (items.len(), batch)
}

/// The durable record that replaces one individually oversized item: the same `seq` and
/// `kind`, its source provenance, and the documented `omittedBytes` placeholder in place of
/// the ordinary `data`.
fn oversized_placeholder(item: &ActivityItem, bytes: usize) -> ActivityItem {
    let mut placeholder = ActivityItem::omitted(item.seq, item.kind, bytes as u64);
    placeholder.source_type = item.source_type.clone();
    placeholder.source_subtype = item.source_subtype.clone();
    placeholder.source_id = item.source_id.clone();
    placeholder.parent_seq = item.parent_seq;
    placeholder.timestamp_ms = item.timestamp_ms;
    placeholder
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{ActivityData, ActivityKind, ActivityStatus, MessageData, MessageRole};

    fn message(seq: u64, text: String) -> ActivityItem {
        ActivityItem::new(
            seq,
            ActivityKind::Message,
            ActivityData::Message(MessageData {
                role: MessageRole::Assistant,
                status: ActivityStatus::Completed,
                text,
                is_synthetic: None,
            }),
        )
    }

    fn tracker() -> ActivityTracker {
        ActivityTracker::new(
            ActivityTailer::new(execution::HarnessKind::Claude, ActivityCheckpoint::fresh()),
            std::path::PathBuf::from("/tmp/nonexistent-events.jsonl"),
        )
    }

    #[test]
    fn the_run_record_uses_the_observed_spawn_and_end_times_from_the_record() {
        let mut record = LocalTaskRecord::new(
            protocol::TaskId::new("XQT72FK80NG5SHTW"),
            protocol::SlotId::new("slot-1"),
            protocol::ExecutorKind::Claude,
            std::path::PathBuf::from("/tmp/task_run"),
        );
        record.started_at_ms = Some(1_700_000_000_000);
        record.ended_at_ms = Some(1_700_000_060_000);
        record.mark_finish_pending();

        let run = tracker().run_record(&record);

        assert_eq!(
            run.started_at_ms,
            Some(1_700_000_000_000),
            "the recorded spawn time is reported instead of an in-memory or upload-time value"
        );
        assert_eq!(
            run.ended_at_ms,
            Some(1_700_000_060_000),
            "the observed end time is reported, not the upload attempt time"
        );
    }

    #[test]
    fn unchanged_live_polls_are_suppressed_only_after_settlement() {
        let mut tracker = tracker();
        let record = LocalTaskRecord::new(
            protocol::TaskId::new("XQT72FK80NG5SHTW"),
            protocol::SlotId::new("slot-1"),
            protocol::ExecutorKind::Claude,
            std::path::PathBuf::from("/tmp/task_run"),
        );
        let mut run = tracker.run_record(&record);
        let poll = |tracker: &ActivityTracker, run: &RunRecord| {
            tracker.take_batch(Some(run.clone()), 8192)
        };
        assert!(poll(&tracker, &run).is_some());
        let retry = poll(&tracker, &run).expect("no ACK yet");
        tracker.settle(ActivityDisposition::Accepted, 0, retry.request.run, false);
        assert!(poll(&tracker, &run).is_none());
        run.model = Some("updated".into());
        let changed = poll(&tracker, &run).expect("model changed");
        tracker.settle(ActivityDisposition::Accepted, 0, changed.request.run, false);
        tracker.queue.push(message(0, "new".into()));
        let item = poll(&tracker, &run).expect("new item");
        tracker.settle(
            ActivityDisposition::Accepted,
            item.covered,
            item.request.run,
            false,
        );
        assert!(poll(&tracker, &run).is_none());
        tracker.finalized = true;
        let end = poll(&tracker, &run).expect("final run without items");
        tracker.settle(ActivityDisposition::Accepted, 0, end.request.run, true);
        assert!(tracker.is_drained());
    }

    #[test]
    fn oversized_run_is_compared_as_sent_and_final_payload_is_still_required() {
        let mut tracker = tracker();
        let run = RunRecord {
            executor_kind: protocol::ExecutorKind::Claude,
            model: Some("m".repeat(10_000)),
            session_id: Some("s".repeat(10_000)),
            started_at_ms: Some(1),
            ended_at_ms: None,
            end_outcome: None,
            usage: None,
        };
        let first = tracker.take_batch(Some(run.clone()), 8192).unwrap();
        assert_ne!(first.request.run.as_ref(), Some(&run));
        assert!(first.request.run.is_some());
        tracker.settle(ActivityDisposition::Accepted, 0, first.request.run, false);
        assert!(tracker.take_batch(Some(run.clone()), 8192).is_none());
        tracker.finalized = true;
        assert!(tracker.take_batch(Some(run), 8192).is_some());
    }

    #[test]
    fn rejecting_a_mixed_batch_does_not_acknowledge_its_run() {
        let mut tracker = tracker();
        let run = RunRecord {
            executor_kind: protocol::ExecutorKind::Pi,
            model: None,
            session_id: None,
            started_at_ms: Some(1),
            ended_at_ms: None,
            end_outcome: None,
            usage: None,
        };
        tracker.queue.push(message(0, "bad item".into()));
        let first = tracker.take_batch(Some(run.clone()), 8192).unwrap();
        tracker.settle(
            ActivityDisposition::Rejected,
            first.covered,
            first.request.run,
            false,
        );
        let plain = tracker.take_batch(Some(run.clone()), 8192).unwrap();
        assert!(plain.request.items.is_empty());
        tracker.settle(ActivityDisposition::Rejected, 0, plain.request.run, false);
        assert!(tracker.take_batch(Some(run.clone()), 8192).is_none());
        tracker.finalized = true;
        tracker.summary = Some("final".into());
        let mixed = tracker.take_batch(Some(run.clone()), 8192).unwrap();
        tracker.settle(ActivityDisposition::Rejected, 0, mixed.request.run, true);
        assert!(!tracker.is_drained());
        let last = tracker.take_batch(Some(run), 8192).unwrap();
        assert!(last.request.summary.is_none());
        tracker.settle(ActivityDisposition::Accepted, 0, last.request.run, true);
        assert!(tracker.is_drained());
    }

    #[test]
    fn an_empty_item_queue_does_not_prove_the_final_payload_was_acknowledged() {
        let mut tracker = tracker();
        tracker.queue = vec![message(0, "one".to_owned())];
        // A non-final acknowledgement drains the item but must not settle the final run.
        tracker.settle(ActivityDisposition::Accepted, 1, None, false);
        assert!(tracker.queue.is_empty());
        assert!(!tracker.is_drained());

        tracker.refresh(true);
        assert!(tracker.queue.is_empty());
        assert!(
            !tracker.is_drained(),
            "the finalized run/summary payload still needs acknowledgement"
        );

        tracker.settle(ActivityDisposition::Accepted, 0, None, true);
        assert!(tracker.is_drained());
    }

    #[test]
    fn a_prefix_is_the_longest_ordered_run_that_fits_the_budget() {
        let items = vec![
            message(1, "a".repeat(40)),
            message(2, "b".repeat(40)),
            message(3, "c".repeat(40)),
        ];
        let one = item_wire_len(&items[0]);
        let envelope = envelope_bytes(None, None);
        // Room for exactly the envelope and two items (plus array framing).
        let budget = envelope + 2 + one * 2 + 1;
        let (count, batch) = split_prefix(&items, envelope, budget);
        assert_eq!(count, 2, "only the ordered prefix that fits is taken");
        assert_eq!(
            batch.iter().map(|item| item.seq).collect::<Vec<_>>(),
            vec![1, 2],
            "order and identity are preserved"
        );
    }

    #[test]
    fn an_individually_oversized_item_becomes_one_deterministic_placeholder() {
        let huge = message(7, "x".repeat(4096));
        let small = message(8, "kept".to_owned());
        // A budget that one item cannot fit, but the placeholder and the next item can.
        let (count, batch) = split_prefix(&[huge, small.clone()], 10, 512);
        assert!(count >= 1, "the oversized record still advances the queue");
        assert_eq!(batch[0].seq, 7, "the placeholder keeps the record's seq");
        assert_eq!(batch[0].kind, ActivityKind::Message);
        assert!(
            batch[0].is_omitted(),
            "the payload is replaced by the documented placeholder"
        );
        assert!(matches!(
            &batch[0].data,
            ActivityData::Omitted(omitted) if omitted.omitted_bytes >= 4096
        ));
        assert!(
            item_wire_len(&batch[0]) < 512,
            "the placeholder itself fits the budget"
        );
        // The following record is not skipped: it is delivered in this batch or the next.
        if !batch.iter().any(|item| item.seq == 8) {
            let (next_count, next) = split_prefix(&[small], 10, 512);
            assert_eq!(next_count, 1);
            assert_eq!(next[0].seq, 8);
        }
    }

    #[test]
    fn an_oversized_summary_is_bounded_and_never_gets_its_own_oversized_request() {
        let mut tracker = tracker();
        tracker.queue = vec![message(1, "kept".to_owned())];
        tracker.summary = Some("s".repeat(16 * 1024));
        let max = 8 * 1024;
        let upload = tracker.take_batch(None, max).expect("an upload");
        let summary = upload.request.summary.as_deref().expect("a Summary field");
        assert!(
            summary.contains("summary omitted by Worker"),
            "the oversized Summary is replaced by an explicit note: {summary}"
        );
        assert!(!upload.request.items.is_empty(), "the record still uploads");
        let encoded = serde_json::to_vec(&ActivityUploadRequest {
            run: upload.request.run.clone(),
            items: upload.request.items.clone(),
            summary: upload.request.summary.clone(),
        })
        .expect("encode the request");
        assert!(
            encoded.len() <= max,
            "the whole request stays within the budget: {}",
            encoded.len()
        );
    }

    #[test]
    fn an_empty_queue_still_uploads_the_final_run_and_summary_payload() {
        let mut tracker = tracker();
        tracker.queue.clear();
        assert!(tracker.take_batch(None, 1024).is_none());
        tracker.summary = Some("done".to_owned());
        let upload = tracker
            .take_batch(None, 1024)
            .expect("the Summary is still owed");
        assert!(upload.request.items.is_empty());
        assert!(upload.checkpoint.is_some());
    }
}

#[cfg(test)]
mod outcome_tests {
    use super::*;
    use execution::HarnessKind;
    use protocol::{CancelState, TaskId};

    fn tracker_with(kind: HarnessKind, events: &str) -> ActivityTracker {
        let directory = tempfile::tempdir().expect("temp dir");
        let path = directory.path().join("events.jsonl");
        std::fs::write(&path, events).expect("events");
        let mut tracker =
            ActivityTracker::new(ActivityTailer::new(kind, ActivityCheckpoint::fresh()), path);
        tracker.refresh(true);
        tracker
    }

    fn record(finish_pending: bool) -> LocalTaskRecord {
        let mut record = LocalTaskRecord::new(
            TaskId::new("PHD3KXCHQHW7159E"),
            protocol::SlotId::new("slot-1"),
            protocol::ExecutorKind::Codex,
            std::path::PathBuf::from("/tmp/task_outcome"),
        );
        record.started_at_ms = Some(1);
        if finish_pending {
            record.mark_finish_pending_at(2);
        }
        record
    }

    const CODEX_FAILED: &str = concat!(
        r#"{"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}"#,
        "\n",
        r#"{"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":"failed","items":[],"error":{"message":"exhausted"}}}}"#,
        "\n",
    );

    #[test]
    fn an_unread_final_suffix_cannot_publish_an_earlier_turn_as_final() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("events.jsonl");
        std::fs::write(&path, CODEX_FAILED).unwrap();
        let mut tracker = ActivityTracker::new(
            ActivityTailer::new(HarnessKind::Codex, ActivityCheckpoint::fresh()),
            path.clone(),
        );
        tracker.refresh(false);
        assert_eq!(tracker.facts().end_outcome, Some(RunEndOutcome::Failed));
        std::fs::remove_file(&path).unwrap();
        tracker.refresh(true);
        assert!(tracker.run_record(&record(true)).end_outcome.is_none());
        assert!(!tracker.is_drained());
        std::fs::write(&path, CODEX_FAILED).unwrap();
        tracker.refresh(true);
        assert_eq!(
            tracker.run_record(&record(true)).end_outcome,
            Some(RunEndOutcome::Failed)
        );
    }

    #[test]
    fn no_outcome_is_reported_while_handling_is_still_live() {
        let tracker = tracker_with(HarnessKind::Codex, CODEX_FAILED);
        assert_eq!(tracker.facts().end_outcome, Some(RunEndOutcome::Failed));
        // Before local handling ends a later append turn could supersede the observation, so
        // it is withheld from the run record.
        assert!(tracker.run_record(&record(false)).end_outcome.is_none());
        assert_eq!(
            tracker.run_record(&record(true)).end_outcome,
            Some(RunEndOutcome::Failed)
        );
    }

    #[test]
    fn a_confirmed_cancellation_suppresses_a_completed_outcome_but_keeps_a_failure() {
        let completed = concat!(
            r#"{"method":"thread/started","params":{"thread":{"id":"th","model":"m"}}}"#,
            "\n",
            r#"{"method":"turn/completed","params":{"threadId":"th","turn":{"id":"tu","status":"completed","items":[],"error":null}}}"#,
            "\n",
        );
        let cancelled = |tracker: &ActivityTracker| {
            let mut record = record(true);
            record.cancel = Some(execution::CancelReport {
                state: CancelState::Confirmed,
                reason: Some("operator".into()),
                acked: false,
            });
            tracker.run_record(&record).end_outcome
        };
        assert_eq!(
            tracker_with(HarnessKind::Codex, completed)
                .run_record(&record(true))
                .end_outcome,
            Some(RunEndOutcome::Completed)
        );
        assert_eq!(
            cancelled(&tracker_with(HarnessKind::Codex, completed)),
            None,
            "a confirmed Myrlet cancellation makes an ordinary ending untruthful to report"
        );
        assert_eq!(
            cancelled(&tracker_with(HarnessKind::Codex, CODEX_FAILED)),
            Some(RunEndOutcome::Failed),
            "conclusive native failure evidence is preserved"
        );

        // An unconfirmed cancellation did not provably end the execution, so the native
        // observation stands.
        let mut uncertain_record = record(true);
        uncertain_record.cancel = Some(execution::CancelReport {
            state: CancelState::Uncertain,
            reason: None,
            acked: false,
        });
        assert_eq!(
            tracker_with(HarnessKind::Codex, completed)
                .run_record(&uncertain_record)
                .end_outcome,
            Some(RunEndOutcome::Completed)
        );
    }
}
