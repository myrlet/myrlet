//! In-memory Activity state for the Tasks this process is handling.
//!
//! Parsing is incremental and the queue is only cleared once the Hub accepts an upload, so
//! a failed or stale upload is retried verbatim: `(taskId, seq)` upserts make that safe.
//! The persisted `activity` checkpoint is the prefix the Hub accepted, so a restart re-parses
//! anything that was never acknowledged.
//!
//! Uploads are bounded by the encoded request size: the Hub caps request bodies at 2 MiB, so
//! one backlog is drained as an ordered prefix rather than one oversized POST. The checkpoint
//! advances only once the queue is fully drained; a partially drained batch is acknowledged
//! in memory only, so a restart re-parses from the last accepted offset and re-upserts the
//! already-uploaded `seq`s idempotently.
//!
//! `seq 0` is always the exact startup prompt the Worker passed, seeded before the first
//! poll, so message and tool-call items follow it in emission order.

use std::path::PathBuf;

use myrlet_protocol::ExecutorKind;
use myrlet_protocol::{ActivityItem, ActivityKind, ActivityUploadRequest, RunRecord, Usage};
use myrlet_worker::ActivityCheckpoint;
use myrlet_worker::ActivityTailer;
use myrlet_worker::LocalTaskRecord;
use myrlet_worker::RunFacts;

/// One bounded upload: the encoded request and the checkpoint to persist once the whole queue
/// is drained.
pub(crate) struct ActivityUpload {
    pub(crate) request: ActivityUploadRequest,
    /// Number of queued items this upload covers (the acknowledged prefix length).
    pub(crate) acknowledged: usize,
    /// Present only when this batch drains the queue, so it may become durable.
    pub(crate) checkpoint: Option<ActivityCheckpoint>,
}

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
        if self.queue.is_empty() && run.is_none() && self.summary.is_none() {
            return None;
        }
        let (run, summary) = fit_envelope(run, self.summary.clone(), max_bytes);
        let envelope = envelope_bytes(run.as_ref(), summary.as_deref());
        let (acknowledged, items) = split_prefix(&self.queue, envelope, max_bytes);
        let drained = acknowledged == self.queue.len();
        Some(ActivityUpload {
            request: ActivityUploadRequest {
                run,
                items,
                harness_summary: summary,
            },
            acknowledged,
            checkpoint: drained.then(|| self.tailer.checkpoint()),
        })
    }

    /// The Hub accepted the upload covering `acknowledged` queued items: drop exactly that
    /// prefix. The persisted checkpoint is the caller's decision, made only when `drained`.
    pub(crate) fn acknowledged(&mut self, acknowledged: usize, final_payload: bool) {
        self.queue.drain(..acknowledged.min(self.queue.len()));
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

    /// The Task's one run record, built only from the locally observed times persisted in
    /// `task.json`: `startedAtMs` is the recorded spawn stamp and `endedAtMs` the moment the
    /// Worker observed handling end — never the time an upload attempt happens to run, so a
    /// retried or post-restart upload still reports the real run window.
    pub(crate) fn run_record(&self, record: &LocalTaskRecord) -> RunRecord {
        let facts = self.facts();
        RunRecord {
            executor_kind: record.executor_kind,
            model: facts.model.clone(),
            session_id: facts.session_id.clone(),
            started_at_ms: record.started_at_ms,
            ended_at_ms: record.ended_at_ms,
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
        harness_summary: summary.map(str::to_owned),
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
        let placeholder = fit_placeholder(item, size, max_bytes.saturating_sub(used));
        used = used.saturating_add(item_wire_len(&placeholder));
        batch.push(placeholder);
    }
    (items.len(), batch)
}

/// The durable record that replaces one individually oversized item: same `seq` and kind,
/// the same `name`/`status` (the name may be dropped only when it itself cannot fit), and
/// exactly one short note where its content was.
fn oversized_placeholder(item: &ActivityItem, bytes: usize) -> ActivityItem {
    let note = bounded_note("record", bytes);
    ActivityItem {
        seq: item.seq,
        kind: item.kind,
        text: Some(note.clone()),
        name: item.name.clone(),
        input: Some(note.clone()),
        output: Some(note),
        is_error: None,
        status: item.status,
    }
}

/// A placeholder that fits `budget`, shrinking its optional free-form fields if needed.
fn fit_placeholder(item: &ActivityItem, bytes: usize, budget: usize) -> ActivityItem {
    let mut placeholder = oversized_placeholder(item, bytes);
    if item_wire_len(&placeholder) > budget {
        placeholder.name = None;
    }
    if item_wire_len(&placeholder) > budget {
        placeholder.text = Some(bounded_note("record", bytes));
        placeholder.input = None;
        placeholder.output = None;
    }
    placeholder
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(seq: u64, text: String) -> ActivityItem {
        ActivityItem {
            seq,
            kind: ActivityKind::Message,
            text: Some(text),
            name: None,
            input: None,
            output: None,
            is_error: None,
            status: None,
        }
    }

    fn tracker() -> ActivityTracker {
        ActivityTracker::new(
            ActivityTailer::new(
                myrlet_worker::HarnessKind::Claude,
                ActivityCheckpoint::fresh(),
            ),
            std::path::PathBuf::from("/tmp/nonexistent-events.jsonl"),
            "startup prompt".to_owned(),
        )
    }

    #[test]
    fn the_run_record_uses_the_observed_spawn_and_end_times_from_the_record() {
        let mut record = LocalTaskRecord::new(
            myrlet_protocol::TaskId::new("task_run"),
            myrlet_protocol::SlotId::new("slot-1"),
            myrlet_protocol::inventory::ExecutorKind::Claude,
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
    fn an_empty_item_queue_does_not_prove_the_final_payload_was_acknowledged() {
        let mut tracker = tracker();
        // A non-final acknowledgement drains the prompt but must not settle the final run.
        tracker.acknowledged(1, false);
        assert!(tracker.queue.is_empty());
        assert!(!tracker.is_drained());

        tracker.refresh(true);
        assert!(tracker.queue.is_empty());
        assert!(
            !tracker.is_drained(),
            "the finalized run/summary payload still needs acknowledgement"
        );

        tracker.acknowledged(0, true);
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
        let text = batch[0].text.as_deref().expect("placeholder note");
        assert!(text.contains("exceeds the 2 MiB upload limit"), "{text}");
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
        let summary = upload
            .request
            .harness_summary
            .as_deref()
            .expect("a Summary field");
        assert!(
            summary.contains("summary omitted by Worker"),
            "the oversized Summary is replaced by an explicit note: {summary}"
        );
        assert!(!upload.request.items.is_empty(), "the record still uploads");
        let encoded = serde_json::to_vec(&ActivityUploadRequest {
            run: upload.request.run.clone(),
            items: upload.request.items.clone(),
            harness_summary: upload.request.harness_summary.clone(),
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
