//! Restart recovery, run **before** the Worker accepts new claims (`worker-protocol.md#restart-recovery`).
//!
//! The per-Task store is loaded once at startup. For every non-terminal record whose Task
//! carries an `executionRef`, the Worker compares the recorded boot ID, process-group ID,
//! and group-leader start time against the live system:
//!
//! - group gone → handling ended: report Finish (or a `confirmed` cancel, when a cancel was
//!   already requested);
//! - leader alive with a matching start time → re-adopt it: a cancel signals the proven group,
//!   and the Worker polls until it disappears before reporting Finish. An interactive
//!   Harness (`claude`, `codex`, `pi`) lost its native control pipe with the old process, so
//!   it is ended at once through the pinned adapter's `cancel` (proven-identity termination;
//!   no Hub cancellation answer is recorded) and then converges Finish the same way;
//! - anything else → `uncertain`, and the group is never signalled. A registered record with
//!   no durable `executionRef` (and no start failure or pending Finish) is in this group: its
//!   process identity cannot be proven, so its Slot stays occupied and nothing is reported.
//!
//! `worker.hello` also lists the retained Task IDs, so the Hub replays any unacknowledged
//! `task.cancel`; a recorded cancel report is re-sent by the normal flush.

use std::sync::Arc;
use std::time::Duration;

use myrlet_protocol::{CancelState, ExecutionRef};

use myrlet_worker::{probe_identity, Probe, ProcessIdentity};
use myrlet_worker::{ActivityTailer, HarnessKind, LocalTaskRecord};

use super::activity::ActivityTracker;
use super::blocking;
use super::RuntimeCore;

/// How often a re-adopted process group is re-probed until it disappears.
const READOPT_POLL: Duration = Duration::from_millis(250);

impl RuntimeCore {
    /// Load the store, re-probe every recorded execution, and seed per-Task entries so a
    /// recovered Task keeps its cancellation and reporting path.
    pub(super) async fn recover(self: Arc<Self>) {
        let records = self.store.load_all();
        tracing::info!(retained = records.len(), "worker recovery starting");
        for record in records {
            if record.finish_acked() {
                continue;
            }
            let entry = self.registry.entry(&record.task_id);
            // An observed exit or an accepted events prefix can outlive the execution reference.
            let submitted = record.execution_ref.is_some()
                || record.group_observed_gone
                || record.activity.offset > 0;
            if let Some(harness) = HarnessKind::for_kind(record.executor_kind)
                .filter(|_| submitted && record.submit_error.is_none())
            {
                // Resume from the durable checkpoint: accepted lines are folded in silently
                // (to rebuild the parser's own state) and are never uploaded again, while
                // `next_seq`, unresolved tool pairing, and run facts carry over.
                let mut tailer = ActivityTailer::new(harness, record.activity.clone());
                tailer.absorb_accepted(&record.events_path());
                entry.seed_activity(ActivityTracker::new(tailer, record.events_path()));
            }
            if let Some(deadline) = record.interactive_wait_deadline_ms {
                // A persisted wait keeps its original deadline across the restart.
                self.arm_wait_expiry(record.task_id.clone(), deadline);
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
                continue;
            };
            match probe(execution_ref.as_str()) {
                Probe::Gone => self.observed_gone(&record).await,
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
    }

    /// Handling ended: record the same observed-gone state the live Slot probe uses, then
    /// wake the exit handler so the ordinary Finish path converges it.
    async fn observed_gone(&self, record: &LocalTaskRecord) {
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
            self.mark_ended(&record.task_id).await;
        }
    }

    /// Re-adopt a proven live group: keep its cancellation path, then watch it disappear.
    fn readopt(self: &Arc<Self>, record: LocalTaskRecord, execution_ref: ExecutionRef) {
        let adapter = self.state().adapters.get(&record.executor_kind).cloned();
        let entry = self.registry.entry(&record.task_id);
        if let Some(adapter) = &adapter {
            entry.pin_adapter(Arc::clone(adapter));
        }
        let interactive = HarnessKind::for_kind(record.executor_kind).is_some();
        if interactive {
            entry.mark_control_lost();
        }
        tracing::info!(task = %record.task_id, "re-adopted a live execution after restart");
        let core = Arc::clone(self);
        tokio::spawn(async move {
            if interactive {
                // The native control pipe died with the previous Worker process and can never
                // be recovered, so the execution is ended now; held messages are lost.
                match &adapter {
                    Some(adapter) => {
                        let state = adapter.cancel(&execution_ref).await;
                        tracing::info!(
                            task = %record.task_id,
                            ?state,
                            "ended a re-adopted interactive execution whose control channel was lost"
                        );
                    }
                    None => tracing::warn!(
                        task = %record.task_id,
                        "no adapter can end a re-adopted interactive execution"
                    ),
                }
            }
            // The recovered process is not our child, so only its disappearance is evidence.
            // A leader that exits before the rest of its group makes the probe `Unprovable`;
            // keep watching until the whole group is observed gone, so the Slot is freed then
            // rather than held forever.
            while probe(execution_ref.as_str()) != Probe::Gone {
                tokio::time::sleep(READOPT_POLL).await;
                if core.shutting_down.load(std::sync::atomic::Ordering::SeqCst) {
                    return;
                }
            }
            core.observed_gone(&record).await;
        });
    }

    /// Record local end of handling and wake the exit handler.
    pub(super) async fn mark_ended(&self, task_id: &myrlet_protocol::TaskId) {
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), |record| {
            record.mark_finish_pending_at(crate::now_ms())
        })
        .await
        {
            Ok(Some(_)) => {}
            Ok(None) => return,
            Err(error) => {
                tracing::warn!(task = %task_id, %error, "end of handling was not saved");
                return;
            }
        }
        let Some(execution_ref) = self
            .store
            .get(task_id)
            .and_then(|record| record.execution_ref)
        else {
            return;
        };
        // A bounded send awaits capacity rather than dropping: the coordinator store update
        // above already durably recorded `finish_pending`, and the report loop converges it
        // even if this wake is delayed by a lagging consumer.
        if self
            .on_exit
            .send(myrlet_worker::HandlingEnded {
                task_id: task_id.clone(),
                execution_ref,
            })
            .await
            .is_err()
        {
            tracing::debug!(task = %task_id, "exit handler gone; Finish stays pending for the report loop");
        }
    }
}

/// The one "the original process group is gone" record transition, shared by restart
/// recovery and the live Slot probe: the Slot may be reused, handling ended, and a recorded
/// cancel is confirmed without losing its reason.
pub(super) fn settle_observed_gone(record: &mut LocalTaskRecord) {
    record.group_observed_gone = true;
    // No execution is left to wait on.
    record.interactive_wait_deadline_ms = None;
    // Handling has ended whether or not anyone asked for it: an operator may have killed the
    // group by hand and no exit handler will ever report it for this process.
    record.mark_finish_pending_at(crate::now_ms());
    if let Some(cancel) = &mut record.cancel {
        if cancel.state != CancelState::Confirmed {
            cancel.state = CancelState::Confirmed;
        }
    }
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
    use myrlet_worker::CancelReport;

    fn record() -> LocalTaskRecord {
        LocalTaskRecord::new(
            myrlet_protocol::TaskId::new("task_cancelled"),
            myrlet_protocol::SlotId::new("slot-1"),
            myrlet_protocol::ExecutorKind::Process,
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
        assert_eq!(cancel.state, CancelState::Confirmed);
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
