//! One Hub-side freshness overlay for every Task read projection.
//!
//! Store reads return durable Task facts only. Connectivity and live control availability
//! come from the Hub's current in-memory connection state and are applied here after every
//! read, keyed by the exact claiming `(workerId, taskId)` pair. A superseded or removed
//! connection is never credited, and a live ID reported by another Worker never makes this
//! Task controllable.

use std::collections::HashSet;

use protocol::{SnapshotTaskSummary, TaskId, TaskReadResponse, TaskRecord, TaskState, WorkerId};

use crate::state::HubState;

/// A snapshot of the current-connection freshness facts for one response.
pub(crate) struct TaskFreshness {
    online: HashSet<WorkerId>,
    live: HashSet<(WorkerId, TaskId)>,
}

impl TaskFreshness {
    pub(crate) fn capture(state: &HubState) -> Self {
        Self {
            online: state.online_map(),
            live: state.live_controls(),
        }
    }

    /// Project live connectivity and control availability onto a full Task record.
    pub(crate) fn apply_record(&self, task: &mut TaskRecord) {
        (task.worker_online, task.control_available) = self.fields(
            task.claimed_worker_id.as_ref(),
            &task.id,
            task.claim_released_at_ms,
            task.state,
        );
    }

    /// Project live connectivity and control availability onto a Snapshot/list summary.
    pub(crate) fn apply_summary(&self, summary: &mut SnapshotTaskSummary) {
        (summary.worker_online, summary.control_available) = self.fields(
            summary.claimed_worker_id.as_ref(),
            &summary.id,
            summary.claim_released_at_ms,
            summary.state,
        );
    }

    /// Project freshness onto one authorized Task read response.
    pub(crate) fn apply_read(&self, read: TaskReadResponse) -> TaskReadResponse {
        match read {
            TaskReadResponse::Full {
                mut task,
                related,
                related_truncated,
            } => {
                self.apply_record(&mut task);
                TaskReadResponse::Full {
                    task,
                    related,
                    related_truncated,
                }
            }
            related => related,
        }
    }

    /// The live connectivity and control facts of one claimed Task.
    ///
    /// `controlAvailable` is true only when the Task's own claiming Worker's current
    /// connection proves a live interactive execution for exactly this Task, the claim is
    /// not released, and the Task is not terminal.
    fn fields(
        &self,
        claimed_worker: Option<&WorkerId>,
        task_id: &TaskId,
        claim_released_at_ms: Option<i64>,
        state: TaskState,
    ) -> (bool, bool) {
        let Some(worker) = claimed_worker else {
            return (false, false);
        };
        let online = self.online.contains(worker);
        let actionable = claim_released_at_ms.is_none() && !state.is_terminal();
        let control = actionable && self.live.contains(&(worker.clone(), task_id.clone()));
        (online, control)
    }
}
