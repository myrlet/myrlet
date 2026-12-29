//! Restart recovery, run **before** the Worker accepts new claims (`worker-protocol.md#restart-recovery`).
//!
//! The per-Task store is loaded once at startup. For every non-terminal record whose Task
//! carries an `executionRef`, the Worker compares the recorded boot ID, process-group ID,
//! and group-leader start time against the live system:
//!
//! - group gone → handling ended: report Finish (or a `confirmed` cancel, when a cancel was
//!   already requested);
//! - leader alive with a matching start time and a live per-Task `shim.sock` whose status
//!   reports the same Harness alive → reconnect that shim, rebuild the native driver/control
//!   channel from the durable lifecycle and raw stdout, keep the execution live, and catch up
//!   Activity, Round settlement, Progress and Result after reconnect;
//! - leader alive with a matching start time without a usable shim → re-adopt it only for
//!   observation: a cancel signals the proven group, and the Worker polls until it disappears
//!   before reporting Finish. An interactive Harness that lost its native control pipe this
//!   way is ended through the configured adapter's `cancel` (proven-identity termination; no
//!   Hub cancellation answer is recorded) and then converges Finish the same way;
//! - anything else → `uncertain`, and the group is never signalled. A registered record with
//!   no durable `executionRef` (and no start failure or pending Finish) is in this group: its
//!   process identity cannot be proven, so its Slot stays occupied and nothing is reported.
//!
//! `worker.hello` also lists the retained Task IDs, so the Hub replays any unacknowledged
//! `task.cancel`; a recorded cancel report is re-sent by the normal flush.

use std::sync::Arc;

use futures::{stream, StreamExt};
use protocol::ExecutionRef;

use execution::{probe_identity, Probe, ProcessIdentity};
use execution::{
    ActivityTailer, ExecutorAdapter, HarnessKind, LocalTaskRecord, RecoverRequest, RecoveryOutcome,
};

use super::activity::ActivityTracker;
use super::blocking;
use super::RuntimeCore;

/// Small fixed bound on per-Task restart recovery probes.
const RECOVERY_CONCURRENCY: usize = 4;

impl RuntimeCore {
    /// Load the store, re-probe every recorded execution, and seed per-Task entries so a
    /// recovered Task keeps its cancellation and reporting path.
    pub(super) async fn recover(self: Arc<Self>) {
        let records = self.store.load_all();
        let adapters = self.adapters_snapshot();
        tracing::info!(retained = records.len(), "worker recovery starting");
        let unfinished: Vec<_> = records
            .into_iter()
            .filter(|record| !record.finish_acked())
            .collect();
        stream::iter(unfinished)
            .for_each_concurrent(RECOVERY_CONCURRENCY, |record| {
                let core = Arc::clone(&self);
                let adapter = adapters.get(&record.executor_key()).cloned();
                async move { core.recover_task(record, adapter).await }
            })
            .await;
    }

    async fn recover_task(
        self: Arc<Self>,
        record: LocalTaskRecord,
        adapter: Option<Arc<dyn ExecutorAdapter>>,
    ) {
        let entry = self.registry.entry(&record.task_id);
        if let Some(adapter) = adapter {
            entry.set_adapter(adapter);
        }
        // An observed exit or an accepted events prefix can outlive the execution reference.
        // A corrupt or unreadable checkpoint is rejected instead of reset to offset/seq 0,
        // which would replay or overwrite an accepted Activity prefix. Lifecycle recovery
        // and the raw archive remain independent.
        let checkpoint = match execution::load_activity_checkpoint(
            &record.task_dir.join("activity.json"),
        ) {
            Ok(mut checkpoint) => {
                // Round boundary offsets are owned by the durable lifecycle Round record,
                // not by whether an Activity upload happened to checkpoint after the
                // transition. Drop any older Activity-only collector snapshot and rebuild
                // from the durable observations.
                checkpoint.rounds.clear();
                Some(checkpoint)
            }
            Err(error) => {
                tracing::warn!(
                    task = %record.task_id,
                    %error,
                    "Activity checkpoint is unreadable; refusing to reset its offset and skipping Activity capture"
                );
                None
            }
        };
        let boundaries = entry.activity_boundaries();
        for round in &record.rounds {
            if round.number == 0 {
                continue;
            }
            if let Some(start_offset) = round.start_offset {
                boundaries.begin(record.task_id.clone(), round.number, start_offset);
                if let Some(end_offset) = round.end_offset {
                    boundaries.settle(&record.task_id, round.number, end_offset);
                }
            }
        }
        if let Some(checkpoint) = checkpoint {
            let submitted = record.execution_ref.is_some()
                || record.group_observed_gone
                || checkpoint.offset > 0;
            if let Some(harness) = HarnessKind::for_kind(record.executor_kind)
                .filter(|_| submitted && record.submit_error.is_none())
            {
                let tailer = ActivityTailer::new(harness, checkpoint)
                    .with_task_id(record.task_id.clone())
                    .with_boundaries(boundaries);
                entry.seed_activity(ActivityTracker::new(tailer, record.events_path()));
            }
        }
        let Some(execution_ref) = record.execution_ref.clone() else {
            // Registered without a durable execution identity. A start failure already
            // converges through the Finish path, and a pending Finish needs no probe.
            // Anything else may be a crash between `submit` and the identity write, so the
            // process cannot be proven either way: nothing is signalled, no cancellation
            // answer or Finish is invented, and the Slot stays occupied.
            if record.submit_error.is_none() && !record.finish_pending() {
                tracing::warn!(
                    task = %record.task_id,
                    "registered execution has no provable identity; leaving it uncertain"
                );
            }
            return;
        };
        if let Some(adapter) = entry
            .adapter()
            .filter(|_| record.shim_socket.is_some() && record.shim_pid.is_some())
        {
            let request = RecoverRequest {
                record: record.clone(),
                lifecycle: self.open_lifecycle(&entry),
                activity_boundaries: Some(entry.activity_boundaries()),
            };
            // The Slot probe must defer to this Task's recovery while replay retries.
            entry.set_runner_managed();
            // Allow a potentially live shim its full status handshake before
            // connecting to the Hub. Gone groups only need a short replay window.
            let startup_wait = match probe(execution_ref.as_str()) {
                Probe::Gone => super::REPORT_POLL,
                _ => execution::CANCEL_ACK_BOUND + super::REPORT_POLL,
            };
            let core = Arc::clone(&self);
            let mut recovery = Box::pin(async move {
                match adapter.recover(request, core.on_exit.clone()).await {
                    RecoveryOutcome::Live => {
                        tracing::info!(
                            task = %record.task_id,
                            "reconnected the surviving per-Task shim after restart"
                        );
                        return;
                    }
                    RecoveryOutcome::Exited { exit_code } => {
                        core.observed_gone(&record, exit_code.map(|code| code == 0))
                            .await;
                    }
                    RecoveryOutcome::Unresolved => {
                        tracing::warn!(
                            task = %record.task_id,
                            "recovered shim exited without proof that its process group is gone; handing the Slot to the probe"
                        );
                    }
                    RecoveryOutcome::Unsupported
                    | RecoveryOutcome::Unreachable
                    | RecoveryOutcome::Mismatched => {
                        core.recover_group(record, execution_ref).await;
                    }
                }
                entry.clear_runner_managed();
            });
            // Keep fast recovery synchronous. A slow Task continues under the same
            // shutdown supervision as its checkpoint pump, without restarting replay.
            if tokio::time::timeout(startup_wait, &mut recovery)
                .await
                .is_err()
            {
                self.lifecycle_tasks
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner)
                    .push(tokio::spawn(recovery));
            }
        } else {
            self.recover_group(record, execution_ref).await;
        }
    }

    async fn recover_group(self: &Arc<Self>, record: LocalTaskRecord, execution_ref: ExecutionRef) {
        match probe(execution_ref.as_str()) {
            Probe::Gone => self.observed_gone(&record, None).await,
            Probe::Alive => self.readopt(record, execution_ref),
            Probe::Unprovable => {
                // Identity cannot be proven, so nothing is signalled; the Slot stays held
                // until a later probe observes the group gone (an operator may end it).
                tracing::warn!(
                    task = %record.task_id,
                    "recorded execution identity is unprovable; leaving it uncertain"
                );
            }
        }
    }

    /// Handling ended: record the same observed-gone state the live Slot probe uses, then
    /// wake the exit handler so the ordinary Finish path converges it.
    async fn observed_gone(&self, record: &LocalTaskRecord, exit_success: Option<bool>) {
        let settled = blocking::update_record(
            Arc::clone(&self.store),
            record.task_id.clone(),
            settle_observed_gone,
        )
        .await
        .unwrap_or_else(|error| {
            tracing::warn!(task = %record.task_id, %error, "observed-gone state was not saved");
            None
        });
        if settled.is_some() {
            // The group is proven gone and the end of handling is durable: converge through
            // the same finalization path the exit handler uses. There is no runner event to
            // wait for, so no separate wake is needed.
            self.conclude_handling(
                &record.task_id,
                protocol::RoundEndReason::Terminated,
                exit_success,
            )
            .await;
        }
    }

    /// Re-adopt a proven live group: keep its cancellation path, then watch it disappear.
    fn readopt(self: &Arc<Self>, record: LocalTaskRecord, execution_ref: ExecutionRef) {
        let entry = self.registry.entry(&record.task_id);
        let adapter = entry
            .adapter()
            .or_else(|| self.adapter_for_key(&record.executor_key()));
        let interactive = HarnessKind::for_kind(record.executor_kind).is_some();
        if interactive {
            entry.mark_control_lost();
        }
        tracing::info!(task = %record.task_id, "re-adopted a live execution after restart");
        if interactive {
            tokio::spawn(async move {
                // The native control pipe died with the previous Worker process and can never
                // be recovered, so the execution is ended now; held messages are lost.
                let state = match &adapter {
                    Some(adapter) => adapter.cancel(&execution_ref).await,
                    // Proven-identity foreign cancellation is config-independent; a removed
                    // Executor or renamed ACP alias must not strand a live process group.
                    None => execution::ProcessRunner::new().cancel(&execution_ref).await,
                };
                tracing::info!(
                    task = %record.task_id,
                    ?state,
                    "handled a re-adopted interactive execution whose control channel was lost"
                );
            });
        }
        // The one Slot probe owns disappearance detection for adopted groups too.
    }
}

/// The one "the original process group is gone" record transition, shared by restart
/// recovery and the live Slot probe: the Slot may be reused, handling ended, and a recorded
/// cancel answer remains immutable.
pub(super) fn settle_observed_gone(record: &mut LocalTaskRecord) {
    record.group_observed_gone = true;
    // Handling has ended whether or not anyone asked for it: an operator may have killed the
    // group by hand and no exit handler will ever report it for this process.
    record.mark_finish_pending_at(crate::now_ms());
}

/// Probe a recorded `executionRef` without ever signalling an unproven group.
pub(super) fn probe(execution_ref: &str) -> Probe {
    match ProcessIdentity::parse(execution_ref) {
        Some(identity) => probe_identity(&identity),
        // An opaque reference carries no provable identity.
        None => Probe::Unprovable,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use execution::CancelReport;
    use protocol::CancelState;

    fn record() -> LocalTaskRecord {
        LocalTaskRecord::new(
            protocol::TaskId::new("XK5JMRZTKWYP6Y63").unwrap(),
            protocol::SlotId::new("slot-1"),
            protocol::ExecutorKind::Process,
            std::path::PathBuf::from("/tmp/task_cancelled"),
        )
    }

    #[test]
    fn opaque_and_malformed_refs_are_unprovable() {
        assert_eq!(probe("exec_1234"), Probe::Unprovable);
        assert_eq!(probe("pg:boot:0:start"), Probe::Unprovable);
        assert_eq!(probe(""), Probe::Unprovable);
    }

    /// Restart recovery and the live Slot probe share one transition, so a cancel keeps its
    /// reason and the record ends up with the same pending flags on either path.
    #[test]
    fn the_shared_observed_gone_settlement_keeps_the_cancel_reason_and_pending_flags() {
        let mut record = record();
        record.cancel = Some(CancelReport {
            state: CancelState::Uncertain,
            reason: Some("operator request".to_owned()),
            acked: false,
        });

        settle_observed_gone(&mut record);

        assert!(record.group_observed_gone);
        assert!(record.finish_pending());
        assert!(
            record.ended_at_ms.is_some(),
            "the observed end time is stamped"
        );
        let cancel = record.cancel.expect("the cancel answer is kept");
        assert_eq!(cancel.state, CancelState::Uncertain);
        assert_eq!(
            cancel.reason.as_deref(),
            Some("operator request"),
            "the recorded reason survives the observed-gone transition"
        );
        assert!(!cancel.acked, "confirmation is not an acknowledgement");
    }

    #[test]
    fn observed_gone_without_a_cancel_still_pends_the_finish() {
        let mut record = record();
        settle_observed_gone(&mut record);
        assert!(record.group_observed_gone);
        assert!(record.finish_pending());
        assert!(record.cancel.is_none());
    }
}

#[cfg(all(test, unix))]
#[path = "recovery_tests.rs"]
mod replay_tests;
