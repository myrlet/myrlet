use super::batching::{envelope_bytes, item_wire_len, oversized_placeholder, split_prefix};
use super::*;
use protocol::{ActivityData, ActivityStatus, MessageData, MessageRole};

fn message(seq: u64, text: String) -> ActivityItem {
    ActivityItem::new(
        seq,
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
        protocol::TaskId::new("XQT72FK80NG5SHTW").unwrap(),
        protocol::SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        std::path::PathBuf::from("/tmp/task_run"),
    );
    record.started_at_ms = Some(1_700_000_000_000);
    record.ended_at_ms = Some(1_700_000_060_000);
    record.mark_finish_pending();

    let run = tracker().run_record(&record);

    assert_eq!(run.started_at_ms, Some(1_700_000_000_000));
    assert_eq!(run.ended_at_ms, Some(1_700_000_060_000));
}

#[test]
fn unchanged_live_polls_are_suppressed_only_after_settlement() {
    let mut tracker = tracker();
    let record = LocalTaskRecord::new(
        protocol::TaskId::new("XQT72FK80NG5SHTW").unwrap(),
        protocol::SlotId::new("slot-1"),
        protocol::ExecutorKind::Claude,
        std::path::PathBuf::from("/tmp/task_run"),
    );
    let mut run = tracker.run_record(&record);
    let poll =
        |tracker: &ActivityTracker, run: &RunRecord| tracker.take_batch(Some(run.clone()), 8192);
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
    let last = tracker.take_batch(Some(run), 8192).unwrap();
    assert!(last.request.items.is_empty());
    tracker.settle(ActivityDisposition::Accepted, 0, last.request.run, true);
    assert!(tracker.is_drained());
}

#[test]
fn an_empty_item_queue_does_not_prove_the_final_payload_was_acknowledged() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private temp dir");
    let mut tracker = ActivityTracker::new(
        ActivityTailer::new(execution::HarnessKind::Claude, ActivityCheckpoint::fresh()),
        directory.path().join("nonexistent-events.jsonl"),
    );
    tracker.queue = vec![message(0, "one".to_owned())];
    // A non-final acknowledgement drains the item but must not settle the final run.
    tracker.settle(ActivityDisposition::Accepted, 1, None, false);
    assert!(tracker.queue.is_empty());
    assert!(!tracker.is_drained());

    let _ = tracker.refresh(true);
    assert!(tracker.queue.is_empty());
    assert!(!tracker.is_drained());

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
    let request = protocol::ActivityUploadRequest {
        run: None,
        items: items[..2].to_vec(),
    };
    let envelope = envelope_bytes(None);
    let budget = serde_json::to_vec(&request).unwrap().len();
    assert_eq!(split_prefix(&items, envelope, budget - 1).0, 1);
    let (count, batch) = split_prefix(&items, envelope, budget);
    assert_eq!(count, 2, "only the ordered prefix that fits is taken");
    assert_eq!(
        batch.iter().map(|item| item.seq).collect::<Vec<_>>(),
        vec![1, 2],
        "order and identity are preserved"
    );
}

#[test]
fn wire_measurement_matches_json_encoding_for_escaped_items_and_runs() {
    let item = message(4, "quote \" newline\n snowman ☃".to_owned());
    assert_eq!(
        item_wire_len(&item),
        serde_json::to_vec(&item).unwrap().len()
    );

    let run = RunRecord {
        executor_kind: protocol::ExecutorKind::Claude,
        model: Some("model \"quoted\"".to_owned()),
        session_id: Some("session/☃".to_owned()),
        started_at_ms: Some(1),
        ended_at_ms: Some(2),
        end_outcome: None,
    };
    let request = ActivityUploadRequest {
        run: Some(run.clone()),
        items: Vec::new(),
    };
    assert_eq!(
        envelope_bytes(Some(&run)),
        serde_json::to_vec(&request).unwrap().len()
    );
    let request = ActivityUploadRequest {
        run: None,
        items: Vec::new(),
    };
    assert_eq!(
        envelope_bytes(None),
        serde_json::to_vec(&request).unwrap().len()
    );
}

#[test]
fn an_individually_oversized_item_becomes_one_deterministic_placeholder() {
    let huge = message(7, "x".repeat(4096));
    let small = message(8, "kept".to_owned());
    let (count, batch) = split_prefix(&[huge, small.clone()], 10, 512);
    assert!(count >= 1, "the oversized record still advances the queue");
    assert_eq!(batch[0].seq, 7, "the placeholder keeps the record's seq");
    assert!(batch[0].is_omitted());
    assert!(matches!(
        &batch[0].data,
        ActivityData::Omitted(omitted) if omitted.omitted_bytes >= 4096
    ));
    assert!(
        item_wire_len(&batch[0]) < 512,
        "the placeholder itself fits the budget"
    );
    if !batch.iter().any(|item| item.seq == 8) {
        let (next_count, next) = split_prefix(&[small], 10, 512);
        assert_eq!(next_count, 1);
        assert_eq!(next[0].seq, 8);
    }
}

#[test]
fn an_omitted_placeholder_preserves_the_original_round_attribution() {
    let mut huge = message(7, "x".repeat(4096));
    huge.round_number = Some(2);
    huge.parent_seq = Some(3);
    let placeholder = oversized_placeholder(&huge, 5000);
    assert!(placeholder.is_omitted());
    assert_eq!(placeholder.round_number, Some(2));
    assert_eq!(placeholder.parent_seq, Some(3));
    assert_eq!(placeholder.seq, 7);
}

#[test]
fn an_observation_over_the_window_is_dropped_without_advancing_the_checkpoint() {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private temp dir");
    let path = directory.path().join("events.jsonl");
    let blocks = vec![r#"{"type":"text","text":"x"}"#; 40_000].join(",");
    let line = format!(r#"{{"type":"assistant","message":{{"content":[{blocks}]}}}}"#);
    protocol::write_private_file_atomic(&path, format!("{line}\n").as_bytes()).expect("events");
    let mut tracker = ActivityTracker::new(
        ActivityTailer::new(execution::HarnessKind::Claude, ActivityCheckpoint::fresh()),
        path,
    );
    let before = tracker.tailer.checkpoint();

    let limit = tracker
        .refresh(false)
        .expect("the observation exceeds the window");

    assert!(tracker.abandoned);
    assert_eq!(limit.items, 40_000);
    assert!(limit.bytes > limit.limit_bytes);
    assert_eq!(limit.limit_bytes, 4 * 1024 * 1024);
    assert!(
        tracker.queue.is_empty(),
        "the oversized observation is dropped as a whole"
    );
    assert_eq!(
        tracker.tailer.checkpoint(),
        before,
        "the cursor and sequence state never advance past the unqueued observation"
    );
    assert!(tracker.take_batch(None, 1024).is_none());
    assert!(tracker.is_drained());
    let _ = tracker.refresh(true);
    assert_eq!(tracker.tailer.checkpoint(), before);
}

#[test]
fn an_empty_queue_still_uploads_the_final_run_payload() {
    let mut tracker = tracker();
    tracker.queue.clear();
    assert!(tracker.take_batch(None, 1024).is_none());
    tracker.finalized = true;
    let run = RunRecord {
        executor_kind: protocol::ExecutorKind::Claude,
        model: None,
        session_id: None,
        started_at_ms: Some(1),
        ended_at_ms: Some(2),
        end_outcome: None,
    };
    let upload = tracker
        .take_batch(Some(run), 1024)
        .expect("the final run is still owed");
    assert!(upload.request.items.is_empty());
    assert!(upload.checkpoint.is_some());
}
