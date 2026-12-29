use super::*;
use execution::HarnessKind;
use protocol::{CancelState, RunEndOutcome, TaskId};

fn private_tempdir() -> tempfile::TempDir {
    use std::os::unix::fs::PermissionsExt;

    let directory = tempfile::tempdir().expect("temp dir");
    std::fs::set_permissions(directory.path(), std::fs::Permissions::from_mode(0o700))
        .expect("private temp dir");
    directory
}

fn tracker_with(kind: HarnessKind, events: &str) -> ActivityTracker {
    let directory = private_tempdir();
    let path = directory.path().join("events.jsonl");
    protocol::write_private_file_atomic(&path, events.as_bytes()).expect("events");
    let mut tracker =
        ActivityTracker::new(ActivityTailer::new(kind, ActivityCheckpoint::fresh()), path);
    let _ = tracker.refresh(true);
    tracker
}

fn record(finish_pending: bool) -> LocalTaskRecord {
    let mut record = LocalTaskRecord::new(
        TaskId::new("PHD3KXCHQHW7159E").unwrap(),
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
    let dir = private_tempdir();
    let path = dir.path().join("events.jsonl");
    protocol::write_private_file_atomic(&path, CODEX_FAILED.as_bytes()).unwrap();
    let mut tracker = ActivityTracker::new(
        ActivityTailer::new(HarnessKind::Codex, ActivityCheckpoint::fresh()),
        path.clone(),
    );
    let _ = tracker.refresh(false);
    assert_eq!(tracker.facts().end_outcome, Some(RunEndOutcome::Failed));
    let batch = tracker
        .take_batch(None, protocol::MAX_REQUEST_BODY_BYTES)
        .unwrap();
    tracker.settle(
        super::ActivityDisposition::Accepted,
        batch.covered,
        None,
        false,
    );
    std::fs::remove_file(&path).unwrap();
    let _ = tracker.refresh(true);
    assert!(tracker.run_record(&record(true)).end_outcome.is_none());
    assert!(!tracker.is_drained());
    protocol::write_private_file_atomic(&path, CODEX_FAILED.as_bytes()).unwrap();
    let _ = tracker.refresh(true);
    assert_eq!(
        tracker.run_record(&record(true)).end_outcome,
        Some(RunEndOutcome::Failed)
    );
}

#[test]
fn no_outcome_is_reported_while_handling_is_still_live() {
    let tracker = tracker_with(HarnessKind::Codex, CODEX_FAILED);
    assert_eq!(tracker.facts().end_outcome, Some(RunEndOutcome::Failed));
    assert!(tracker.run_record(&record(false)).end_outcome.is_none());
    assert_eq!(
        tracker.run_record(&record(true)).end_outcome,
        Some(RunEndOutcome::Failed)
    );
}

#[test]
fn an_acknowledged_finish_keeps_the_observed_native_outcome() {
    let tracker = tracker_with(HarnessKind::Codex, CODEX_FAILED);
    let mut acknowledged = record(true);
    acknowledged.mark_finish_acked();
    assert_eq!(
        tracker.run_record(&acknowledged).end_outcome,
        Some(RunEndOutcome::Failed),
        "a final Activity retry after Finish ACK still carries the observed outcome"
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
