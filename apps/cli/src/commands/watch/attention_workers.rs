//! Worker connectivity and approval polling for `watch --until attention`.

use std::collections::HashMap;

use tokio::time::Instant;

use client::Client;
use protocol::{SnapshotWorker, WorkerApprovalStatus, WorkerId};

use super::{runtime, TARGET_POLL_INTERVAL};
use crate::output::{WatchWorkerEvent, WatchWorkerEventKind};
use crate::CliError;

/// One authoritative Worker-list poll.
pub(super) enum WorkerStep {
    Ready(Vec<WatchWorkerEvent>),
    Retry,
    TimedOut,
}

#[derive(Clone, Copy)]
struct WorkerBaseline {
    online: bool,
    revoked: bool,
    approval: WorkerApprovalStatus,
}

impl From<&SnapshotWorker> for WorkerBaseline {
    fn from(worker: &SnapshotWorker) -> Self {
        Self {
            online: worker.online,
            revoked: worker.revoked,
            approval: worker.approval,
        }
    }
}

/// Tracks the first successful Worker list as a baseline and reports later transitions.
pub(super) struct WorkerWatch {
    armed: bool,
    known: HashMap<WorkerId, WorkerBaseline>,
}

impl WorkerWatch {
    pub(super) fn new() -> Self {
        Self {
            armed: false,
            known: HashMap::new(),
        }
    }

    pub(super) async fn poll(
        &mut self,
        client: &Client,
        deadline: Option<Instant>,
    ) -> Result<WorkerStep, CliError> {
        let interval_end = Instant::now() + TARGET_POLL_INTERVAL;
        let end = deadline.map_or(interval_end, |deadline| deadline.min(interval_end));
        let workers = match tokio::time::timeout_at(end, client.list_workers()).await {
            Ok(Ok(response)) => response.workers,
            Ok(Err(error)) if error.is_retryable() => return Ok(WorkerStep::Retry),
            Ok(Err(error)) => return Err(runtime(error)),
            Err(_) => {
                return Ok(
                    if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                        WorkerStep::TimedOut
                    } else {
                        WorkerStep::Retry
                    },
                );
            }
        };
        if !self.armed {
            self.known = workers
                .iter()
                .map(|worker| (worker.worker_id.clone(), WorkerBaseline::from(worker)))
                .collect();
            self.armed = true;
            return Ok(WorkerStep::Ready(Vec::new()));
        }
        let mut events = Vec::new();
        for worker in &workers {
            let current = WorkerBaseline::from(worker);
            match self.known.get(&worker.worker_id) {
                Some(previous) => {
                    if !previous.revoked
                        && previous.approval == WorkerApprovalStatus::Approved
                        && previous.online
                        && current.approval == WorkerApprovalStatus::Approved
                        && !current.revoked
                        && !current.online
                    {
                        events.push(WatchWorkerEvent::new(
                            worker.worker_id.clone(),
                            WatchWorkerEventKind::Offline,
                        ));
                    }
                    // A revoked Worker re-pairing with the same ID starts a new pending
                    // approval decision and must wake like any other pending Worker.
                    if !current.revoked
                        && current.approval == WorkerApprovalStatus::Pending
                        && (previous.revoked || previous.approval != WorkerApprovalStatus::Pending)
                    {
                        events.push(WatchWorkerEvent::new(
                            worker.worker_id.clone(),
                            WatchWorkerEventKind::PendingApproval,
                        ));
                    }
                }
                None => {
                    if !current.revoked && current.approval == WorkerApprovalStatus::Pending {
                        events.push(WatchWorkerEvent::new(
                            worker.worker_id.clone(),
                            WatchWorkerEventKind::PendingApproval,
                        ));
                    }
                }
            }
            self.known.insert(worker.worker_id.clone(), current);
        }
        Ok(WorkerStep::Ready(events))
    }
}
