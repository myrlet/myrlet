//! Inbox and Space Chat attention scan.
//!
//! Each scan has fixed page, match-count, and serialized-byte budgets. Exhausting a
//! budget returns the matches already proven plus an opaque continuation cursor; the
//! baseline of any source range not fully covered stays unadvanced so the next call
//! resumes that same scan in order exactly once. A deadline may therefore end the
//! watch only between scans instead of interrupting a walk with no resume path.

use std::collections::{HashMap, VecDeque};

use protocol::{
    SnapshotWorker, SpaceId, TaskStatus, WatchDecision, WatchTerminal, WatchWorkerBaseline,
    WatchWorkerTracker, WorkerApprovalStatus,
};
use store::reads::FailedTaskCursor;

use super::super::{scoped_coordinator, store};
use crate::state::HubState;

mod budget;
mod continuation;
mod source;

use budget::{ScanBudget, FAILED_TASK_PAGE};
use continuation::{build_continuation, decode_continuation};
use source::{encode_inbox_position, Position, Scan, SourceStep};

pub(super) enum AttentionStep {
    /// The open scan has another page. The permit is released before it is read.
    Continue,
    /// The scan is caught up and no new signal was observed.
    Idle,
    Ready(Box<WatchDecision>),
}

pub(super) fn deadline_stops_scan(scan_in_flight: bool, expired: bool) -> bool {
    expired && !scan_in_flight
}

pub(super) struct AttentionWatcher {
    space: Option<SpaceId>,
    inbox_baseline: Option<Position>,
    failed_watermark: Option<FailedTaskCursor>,
    workers: WatchWorkerTracker,
    chat_baselines: HashMap<String, Position>,
    budget: ScanBudget,
    scan: Option<Scan>,
}

impl AttentionWatcher {
    pub(super) async fn baseline(state: &HubState, space: Option<SpaceId>) -> Result<Self, String> {
        Self::baseline_with_budget(state, space, ScanBudget::default()).await
    }

    async fn baseline_with_budget(
        state: &HubState,
        space: Option<SpaceId>,
        budget: ScanBudget,
    ) -> Result<Self, String> {
        let inbox = store(state.store.inbox_list(scoped_coordinator()?, 1, None).await)?;
        let inbox_baseline = inbox
            .messages
            .first()
            .map(|message| (message.created_at_ms, message.id.clone()));
        let failed_watermark = store(state.store.failed_task_watermark().await)?;
        let mut workers = WatchWorkerTracker::new();
        workers.arm(&worker_snapshots(state).await?);
        let mut chat_baselines = HashMap::new();
        for space_id in tracked_spaces(state, space.as_ref()).await? {
            if let Some(newest) = newest_space_message(state, &space_id).await? {
                chat_baselines.insert(space_id.as_str().to_owned(), newest);
            }
        }
        Ok(Self {
            space,
            inbox_baseline,
            failed_watermark,
            workers,
            chat_baselines,
            budget,
            scan: None,
        })
    }

    /// Resume an attention scan that stopped at its budget.
    pub(super) async fn resume(
        state: &HubState,
        space: Option<SpaceId>,
        continuation: &str,
    ) -> Result<Self, String> {
        Self::resume_with_budget(state, space, continuation, ScanBudget::default()).await
    }

    async fn resume_with_budget(
        state: &HubState,
        space: Option<SpaceId>,
        raw: &str,
        budget: ScanBudget,
    ) -> Result<Self, String> {
        let mut continuation = decode_continuation(raw)?;
        if continuation.space != space {
            return Err("continuation does not match the requested space_id".to_owned());
        }
        for current in tracked_spaces(state, space.as_ref()).await? {
            if !continuation.spaces.contains(&current) {
                continuation.spaces.push(current);
            }
        }
        let failed_watermark = continuation
            .failed_baseline
            .map(|baseline| FailedTaskCursor {
                terminal_at_ms: baseline.terminal_at_ms,
                id: baseline.id,
            });
        let mut workers = WatchWorkerTracker::new();
        let mut worker_baselines = Vec::with_capacity(
            continuation.online_worker_baselines.len()
                + continuation.pending_worker_baselines.len(),
        );
        for worker_id in continuation.online_worker_baselines {
            worker_baselines.push((
                worker_id,
                WatchWorkerBaseline {
                    online: true,
                    revoked: false,
                    approval: WorkerApprovalStatus::Approved,
                },
            ));
        }
        for worker_id in continuation.pending_worker_baselines {
            worker_baselines.push((
                worker_id,
                WatchWorkerBaseline {
                    online: false,
                    revoked: false,
                    approval: WorkerApprovalStatus::Pending,
                },
            ));
        }
        workers.restore(worker_baselines);
        let chat_baselines = continuation
            .chat_baselines
            .into_iter()
            .map(|(space, position)| (space.as_str().to_owned(), position))
            .collect();
        let scan = Scan {
            inbox_resume: continuation.inbox_resume,
            inbox_newest: continuation.inbox_newest,
            inbox_finished: continuation.inbox_finished,
            spaces: continuation.spaces,
            index: continuation.index,
            before: continuation.before,
            chat_newest: continuation.chat_newest,
            pending_workers: continuation.pending_worker_events,
            ..Scan::default()
        };
        Ok(Self {
            space,
            inbox_baseline: continuation.inbox_baseline,
            failed_watermark,
            workers,
            chat_baselines,
            budget,
            scan: Some(scan),
        })
    }

    /// Read at most one Inbox page and one Space Chat page within the scan budget, then
    /// either continue the same scan, publish proven signals, or return a continuation.
    pub(super) async fn step(&mut self, state: &HubState) -> Result<AttentionStep, String> {
        let budget = self.budget;
        let scan = match &mut self.scan {
            Some(scan) => scan,
            None => self.scan.insert(Scan {
                spaces: tracked_spaces(state, self.space.as_ref()).await?,
                ..Scan::default()
            }),
        };
        let failures = store(
            state
                .store
                .failed_tasks_after(self.failed_watermark.clone(), FAILED_TASK_PAGE + 1)
                .await,
        )?;
        let mut failed_backlog = false;
        let mut terminal_full = false;
        for (processed, cursor) in failures.into_iter().enumerate() {
            if processed == FAILED_TASK_PAGE {
                failed_backlog = true;
                break;
            }
            let terminal = WatchTerminal::task(cursor.id.to_string(), TaskStatus::Failed);
            if scan.push_terminal(terminal, &budget)?.is_some() {
                terminal_full = true;
                break;
            }
            self.failed_watermark = Some(cursor);
        }
        let mut worker_events = VecDeque::from(std::mem::take(&mut scan.pending_workers));
        worker_events.extend(self.workers.observe(&worker_snapshots(state).await?));
        while let Some(event) = worker_events.pop_front() {
            if let Some(event) = scan.push_worker(event, &budget)? {
                scan.pending_workers.push(event);
                scan.pending_workers.extend(worker_events);
                break;
            }
        }

        let mut exhausted = terminal_full || failed_backlog || !scan.pending_workers.is_empty();
        if !exhausted && !scan.inbox_finished {
            match scan
                .read_inbox_page(state, self.inbox_baseline.as_ref(), &budget)
                .await?
            {
                SourceStep::Continue => {}
                SourceStep::Finished => {
                    self.inbox_baseline = self.inbox_baseline.take().max(scan.inbox_newest.clone());
                }
                SourceStep::Exhausted => exhausted = true,
            }
        }
        if !exhausted {
            if let Some(space) = scan.spaces.get(scan.index).cloned() {
                let previous_baseline = self.chat_baselines.get(space.as_str()).cloned();
                match scan
                    .read_chat_page(state, space.clone(), previous_baseline.as_ref(), &budget)
                    .await?
                {
                    SourceStep::Continue => {}
                    SourceStep::Finished => {
                        let newest = scan.chat_newest.take();
                        scan.before = None;
                        scan.index += 1;
                        if let Some(newest) = newest {
                            if previous_baseline.is_none_or(|previous| newest > previous) {
                                self.chat_baselines
                                    .insert(space.as_str().to_owned(), newest);
                            }
                        }
                    }
                    SourceStep::Exhausted => exhausted = true,
                }
            }
        }

        if failed_backlog && !scan.usage.budget_reached(&budget) {
            return Ok(AttentionStep::Continue);
        }
        if !exhausted && scan.inbox_finished && scan.index >= scan.spaces.len() {
            let cursor = scan.inbox_newest.as_ref().map(encode_inbox_position);
            let decision = scan.take_decision(cursor);
            self.scan = None;
            return Ok(match decision {
                Some(decision) => AttentionStep::Ready(Box::new(decision)),
                None => AttentionStep::Idle,
            });
        }
        if !exhausted && !scan.usage.budget_reached(&budget) {
            return Ok(AttentionStep::Continue);
        }

        let continuation = build_continuation(
            self.space.as_ref(),
            self.inbox_baseline.as_ref(),
            self.failed_watermark.as_ref(),
            &self.workers,
            &self.chat_baselines,
            scan,
        )?;
        let cursor = if scan.inbox_finished {
            scan.inbox_newest.as_ref().map(encode_inbox_position)
        } else {
            None
        };
        let decision = scan
            .take_decision(cursor)
            .unwrap_or_else(|| WatchDecision::timeout(Vec::new()))
            .with_continuation(Some(continuation));
        self.scan = None;
        Ok(AttentionStep::Ready(Box::new(decision)))
    }

    pub(super) fn scan_in_flight(&self) -> bool {
        self.scan.is_some()
    }

    pub(super) fn deadline_decision(&mut self) -> WatchDecision {
        let Some(scan) = &mut self.scan else {
            return WatchDecision::timeout(Vec::new());
        };
        // A partial walk can only report the last fully covered Inbox position.
        let position = if scan.inbox_finished {
            &scan.inbox_newest
        } else {
            &self.inbox_baseline
        };
        let cursor = position.as_ref().map(encode_inbox_position);
        scan.take_decision(cursor.clone()).unwrap_or_else(|| {
            WatchDecision::timeout(Vec::new())
                .with_inbox_cursor(cursor.filter(|_| !scan.inbox_finished))
        })
    }
}

pub(super) async fn worker_snapshots(state: &HubState) -> Result<Vec<SnapshotWorker>, String> {
    store(
        state
            .store
            .list_workers(state.online_map(), state.metrics.all())
            .await,
    )
}

async fn tracked_spaces(state: &HubState, fixed: Option<&SpaceId>) -> Result<Vec<SpaceId>, String> {
    if let Some(space) = fixed {
        return Ok(vec![space.clone()]);
    }
    let spaces = store(state.store.list_spaces().await)?;
    Ok(spaces.spaces.into_iter().map(|space| space.id).collect())
}

async fn newest_space_message(
    state: &HubState,
    space: &SpaceId,
) -> Result<Option<Position>, String> {
    let page = store(
        state
            .store
            .space_message_list(scoped_coordinator()?, space.clone(), 1, None)
            .await,
    )?;
    Ok(page
        .messages
        .first()
        .map(|message| (message.created_at_ms, message.id.clone())))
}

#[cfg(test)]
#[path = "scan_tests.rs"]
mod tests;
