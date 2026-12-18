//! Read helpers for the durable claim/Report state a test asserts on after driving the Hub.

use execution::TaskStore;
use protocol::{MyrletHome, ProgressFileDocument, ProgressReportRequest, SlotId, TaskId};

/// A one-step Progress report at a fixed stamp, for direct reporter assertions.
pub fn progress_report(
    observed_at_ms: i64,
    index: u32,
    title: &str,
    estimate_min: u32,
) -> ProgressReportRequest {
    ProgressReportRequest {
        observed_at_ms,
        round_number: 1,
        report: ProgressFileDocument {
            progress: vec![protocol::ProgressStep {
                index,
                title: title.to_owned(),
                status: protocol::StepStatus::Running,
                detail: None,
                estimate_min,
                started_at_ms: None,
                ended_at_ms: None,
            }],
        },
    }
}

/// Read the durable per-Task record the Worker wrote to `tasks/<id>/task.json`.
pub fn stored_record(home: &MyrletHome, task_id: &str) -> Option<execution::LocalTaskRecord> {
    TaskStore::open(home.worker_tasks_dir())
        .ok()
        .and_then(|store| store.get(&TaskId::new(task_id).unwrap()))
}

/// Occupied Slots as recorded in the durable per-Task `task.json` files.
pub fn occupied_slots(home: &MyrletHome) -> Vec<SlotId> {
    TaskStore::open(home.worker_tasks_dir())
        .map(|store| store.occupied_slots())
        .unwrap_or_default()
}

/// Number of Task records retained in the durable store.
pub fn retained_task_count(home: &MyrletHome) -> usize {
    TaskStore::open(home.worker_tasks_dir())
        .map(|store| store.len())
        .unwrap_or_default()
}
