//! Lifecycle, Finish, settlement, archive, and retention state transitions.

use protocol::{
    LifecycleEvent, TASK_ARCHIVE_AFTER_TERMINAL_MS, TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS,
};

use super::task::LocalTaskRecord;
use super::{FinishState, PendingProgress};

impl LocalTaskRecord {
    /// The Hub enters Closing implicitly on ordinary Auto completion (including
    /// a startup rejection). Remember that fact alongside the report, not as an
    /// extra Closing event. Manual Idle and interrupted Auto turns stay usable.
    pub fn enqueue_driver_event(&mut self, event: LifecycleEvent, observed_at_ms: i64) {
        if matches!(
            event,
            LifecycleEvent::Settle {
                reason: protocol::RoundEndReason::Idle,
                ..
            } | LifecycleEvent::Rejected { request_id: None }
        ) && self.task_definition.as_ref().is_some_and(|task| {
            task.execution.completion_policy == protocol::CompletionPolicy::Auto
        }) {
            self.lifecycle.closing_announced = true;
        }
        self.lifecycle.enqueue(event, observed_at_ms);
    }

    /// Whether local handling has ended and the Finish report is still owed.
    pub fn finish_pending(&self) -> bool {
        self.finish == Some(FinishState::Pending)
    }

    /// Whether the Hub accepted the Finish.
    pub fn finish_acked(&self) -> bool {
        self.finish == Some(FinishState::Acked)
    }

    /// Record end of handling without ever downgrading an acknowledged Finish.
    pub fn mark_finish_pending(&mut self) {
        if self.finish != Some(FinishState::Acked) {
            self.finish = Some(FinishState::Pending);
        }
    }

    /// Record end of handling together with the locally observed time, once.
    pub fn mark_finish_pending_at(&mut self, ended_at_ms: i64) {
        self.mark_finish_pending();
        self.ended_at_ms.get_or_insert(ended_at_ms);
    }

    /// Record an accepted Finish.
    pub fn mark_finish_acked(&mut self) {
        self.finish = Some(FinishState::Acked);
    }

    /// Whether the Task's Slot is still occupied. A Slot frees only once the Finish is
    /// acknowledged or the Worker observed the original process group gone.
    pub fn occupies_slot(&self) -> bool {
        !self.finish_acked() && !self.group_observed_gone
    }

    /// A pending Round Progress intent, if any.
    pub fn progress_pending(&self) -> Option<&PendingProgress> {
        self.round_progress
            .iter()
            .find_map(|round| round.pending.as_ref())
    }

    /// Whether this Task needs no further progress polling: its Finish is acknowledged, or
    /// a Finish report is already durable in the lifecycle queue.
    pub fn finish_acknowledged_or_owed(&self) -> bool {
        self.finish_acked() || self.lifecycle_is_finishing()
    }

    /// Whether handling has been concluded, so no further Round transition may be appended.
    ///
    /// A late telemetry observation may still extend the persisted Activity range, but it can
    /// never add a `Begin` or `Settle` after the durable `Finish` (or after the local end of
    /// handling that precedes it).
    pub fn lifecycle_concluded(&self) -> bool {
        self.finish_pending() || self.finish_acknowledged_or_owed()
    }

    /// Whether the lifecycle queue's newest report is Finish (handling has been concluded).
    pub fn lifecycle_is_finishing(&self) -> bool {
        matches!(
            self.lifecycle.pending.back().map(|pending| &pending.event),
            Some(LifecycleEvent::Finish)
        )
    }

    /// Whether nothing is still owed to the Hub: the Finish is acknowledged, the lifecycle
    /// queue is empty, and no Round fact, Result intent, Progress intent, Deliverable
    /// operation, or unacked cancel remains.
    ///
    /// A pending Round Result or Usage keeps the Task in the work set after Finish so its
    /// independent upload can still be retried; Finish never blocks on it, and it never
    /// blocks Finish.
    pub fn settled(&self) -> bool {
        self.finish_acked()
            && self.lifecycle.head().is_none()
            && self.result_pending.is_none()
            && self
                .rounds
                .iter()
                .all(|round| !round.result_pending && !round.usage_pending && !round.tool_pending)
            && self
                .round_progress
                .iter()
                .all(|round| round.pending.is_none())
            && self.cancel.as_ref().is_none_or(|cancel| cancel.acked)
            && self.deliverable_settled()
    }

    /// Whether every Deliverable operation is acknowledged and no staged copy remains owed.
    pub fn deliverable_settled(&self) -> bool {
        self.deliverable_artifacts
            .iter()
            .all(|artifact| artifact.confirmed && !artifact.remove_pending)
            && self
                .deliverable_links
                .iter()
                .all(|link| link.registered && !link.remove_pending)
    }

    /// Whether this Task's Harness stdout must be archived on the Hub.
    pub fn archive_required(&self) -> bool {
        self.submit_error.is_none() && crate::HarnessKind::for_kind(self.executor_kind).is_some()
    }

    /// Whether the archive no longer blocks local pruning.
    pub fn archive_settled(&self) -> bool {
        !self.archive_required() || self.archive_confirmed
    }

    /// Whether the Hub's archive stamp is old enough to remove the local runtime directory.
    pub fn cleanup_due(&self, now_ms: i64) -> bool {
        self.archived_at_ms.is_some_and(|archived_at_ms| {
            now_ms >= archived_at_ms.saturating_add(TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS)
        })
    }

    /// Whether it is time to ask the Hub for this Task's archive stamp.
    ///
    /// The probe waits for a known local terminal stamp at least the Hub archive delay old,
    /// so an unknown terminal time defers rather than probing immediately.
    pub fn archive_probe_due(&self, now_ms: i64) -> bool {
        self.archived_at_ms.is_none()
            && self.terminal_at_ms.is_some_and(|terminal_at_ms| {
                now_ms >= terminal_at_ms.saturating_add(TASK_ARCHIVE_AFTER_TERMINAL_MS)
            })
    }
}
