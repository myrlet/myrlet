//! Bounded Activity upload: one accepted queue prefix at a time, with its checkpoint saved
//! only after the queue drains.

use std::sync::Arc;

use execution::LocalTaskRecord;

use super::super::activity::ActivityDisposition;
use super::super::registry::TaskEntry;
use super::super::RuntimeCore;
use worker_sdk::reporting::ReportError;

/// Conservative per-request Activity budget, below the shared Hub request-body bound.
const MAX_ACTIVITY_REQUEST_BYTES: usize = protocol::MAX_REQUEST_BODY_BYTES - 16 * 1024;

/// Whether handling has ended for a Task. A Finish acknowledgment proves handling already
/// ended, so the final Activity upload and its run record stay finalized after the ACK.
pub(super) fn handling_ended(record: &LocalTaskRecord) -> bool {
    record.finish_pending() || record.finish_acked()
}

impl RuntimeCore {
    /// One bounded best-effort attempt. Never replay gaps.
    pub(super) async fn upload_activity(
        &self,
        entry: &Arc<TaskEntry>,
        record: &LocalTaskRecord,
        connection_id: &str,
    ) -> bool {
        let upload = entry
            .with_activity(|tracker| {
                tracker.refresh(handling_ended(record));
                if tracker.is_drained() {
                    return None;
                }
                let run = tracker.run_record(record);
                tracker.take_batch(Some(run), MAX_ACTIVITY_REQUEST_BYTES)
            })
            .flatten();
        let Some(upload) = upload else {
            return entry.activity_drained();
        };
        let call =
            self.reporter
                .post_activity(Some(connection_id), &record.task_id, &upload.request);
        let disposition = match tokio::time::timeout(std::time::Duration::from_secs(2), call).await
        {
            Ok(Ok(_)) => ActivityDisposition::Accepted,
            failed => {
                if matches!(failed, Ok(Err(ReportError::StaleWrite(_)))) {
                    self.stale_write(connection_id);
                }
                tracing::debug!(task=%record.task_id,"dropping unavailable Activity batch");
                ActivityDisposition::Rejected
            }
        };
        if let Some(checkpoint) = upload.checkpoint.clone() {
            let path = record.task_dir.join("activity.json");
            if let Err(error) = execution::save_activity_checkpoint(&path, &checkpoint) {
                tracing::warn!(
                    task = %record.task_id,
                    %error,
                    ?disposition,
                    "Activity checkpoint was not saved"
                );
                return false;
            }
        }
        entry.with_activity(|tracker| {
            tracker.settle(
                disposition,
                upload.covered,
                upload.request.run,
                handling_ended(record),
            )
        });
        entry.activity_drained()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::{ExecutorKind, SlotId, TaskId};

    #[test]
    fn an_acknowledged_finish_still_counts_as_handling_ended() {
        let mut record = LocalTaskRecord::new(
            TaskId::new("PHD3KXCHQHW7159E").unwrap(),
            SlotId::new("slot-1"),
            ExecutorKind::Claude,
            std::path::PathBuf::from("/tmp/task_activity_ended"),
        );
        assert!(!handling_ended(&record));
        record.mark_finish_pending_at(2);
        assert!(handling_ended(&record));
        record.mark_finish_acked();
        assert!(
            !record.finish_pending() && record.finish_acked(),
            "the fixture reaches the acknowledged state"
        );
        assert!(
            handling_ended(&record),
            "a final Activity upload retried after Finish ACK must stay finalized"
        );
    }
}
