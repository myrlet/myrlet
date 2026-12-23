//! The post-registration half of Claim admission: build the startup prompt and submit
//! exactly once — on a task of its own.
//!
//! Registration (`claims.rs`) stays on the session loop, so the single-claim and
//! never-run-twice rules are unchanged. What follows can take tens of seconds (a Codex
//! App Server open, a startup write), which must never stop heartbeats, cancellation or
//! control. The Task's `admission` lock is held from before the spawn until the execution
//! identity is recorded or a start failure is saved, so a `task.cancel` waits for a real
//! execution to cancel instead of answering for nothing, and drain waits for every in-flight
//! admission before it cancels what still runs.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use execution::{
    build_startup_prompt, ActivityCheckpoint, ActivityTailer, AdapterError, ExecutorAdapter,
    HarnessKind, LocalTaskRecord, SpawnCallback, SpawnInfo, SubmitRequest,
};
use protocol::{ExecutionRef, ExecutorKind, TaskDefinition, TaskId};

use super::activity::ActivityTracker;
use super::blocking;
use super::registry::TaskEntry;
use super::RuntimeCore;

/// Everything one registered Task needs to be launched.
pub(super) struct Launch {
    pub(super) task_id: TaskId,
    pub(super) task: TaskDefinition,
    pub(super) kind: ExecutorKind,
    pub(super) adapter: Arc<dyn ExecutorAdapter>,
    pub(super) task_dir: PathBuf,
    pub(super) events_path: PathBuf,
}

/// Counts one in-flight admission for drain.
struct Admitting(Arc<RuntimeCore>);

impl Drop for Admitting {
    fn drop(&mut self) {
        self.0.admitting.fetch_sub(1, Ordering::SeqCst);
    }
}

impl RuntimeCore {
    /// Launch a registered Task on its own task, holding its admission lock throughout.
    pub(super) async fn spawn_launch(self: &Arc<Self>, entry: &TaskEntry, launch: Launch) {
        self.admitting.fetch_add(1, Ordering::SeqCst);
        let admitting = Admitting(Arc::clone(self));
        // Taken before the spawn, so no later frame can observe the Task unlocked.
        let admission = Arc::clone(&entry.admission).lock_owned().await;
        let core = Arc::clone(self);
        tokio::spawn(async move {
            core.launch(launch).await;
            drop(admission);
            drop(admitting);
        });
    }

    /// Whether any registered Task is still being launched.
    pub(super) fn admissions_in_flight(&self) -> bool {
        self.admitting.load(Ordering::SeqCst) > 0
    }

    async fn launch(self: &Arc<Self>, launch: Launch) {
        let Launch {
            task_id,
            task,
            kind,
            adapter,
            task_dir,
            events_path,
        } = launch;
        let entry = self.registry.entry(&task_id);
        let activity_boundaries = entry.activity_boundaries();
        // The lifecycle pump must exist before submission because the driver publishes its
        // first Round signal there. Activity is seeded only after submission succeeds, so a
        // slow failed start never uploads Activity.
        let lifecycle = self.open_lifecycle(&entry);
        // A plain process has no native boundary: its Round begins at this successful spawn,
        // recorded through the same durable queue as a driver Begin.
        let harness = HarnessKind::for_kind(kind);
        let begin = harness.is_none();
        let on_spawn = {
            let store = Arc::clone(&self.store);
            let task_id = task_id.clone();
            let entry = Arc::clone(&entry);
            SpawnCallback::new(move |spawned: SpawnInfo| {
                let store = Arc::clone(&store);
                let task_id = task_id.clone();
                let entry = Arc::clone(&entry);
                async move {
                    // Publish Runner ownership before the execution reference becomes visible
                    // to the Slot probe; a failed submission clears it below.
                    entry.set_runner_managed();
                    let started_at_ms = crate::now_ms();
                    match blocking::update_record(store, task_id.clone(), move |record| {
                        persist_spawn(
                            record,
                            spawned.execution_ref,
                            spawned.shim,
                            started_at_ms,
                            begin,
                        );
                    })
                    .await
                    {
                        Ok(Some(_)) => {}
                        Ok(None) => {
                            tracing::warn!(
                                task = %task_id,
                                "spawned execution reference has no local Task record"
                            );
                        }
                        Err(error) => {
                            tracing::warn!(
                                task = %task_id,
                                %error,
                                "execution reference was not saved at spawn"
                            );
                        }
                    }
                }
            })
        };
        let request = SubmitRequest {
            task_id: task_id.clone(),
            task,
            task_dir,
            // Compose the one byte-stable bootstrap exactly once, so every Harness receives
            // the same minimal prompt with this Task's registered ID.
            startup_prompt: build_startup_prompt(&task_id),
            hub_url: Some(self.hub_url()),
            hub_ca_file: self.hub_ca_file(),
            lifecycle,
            activity_boundaries: Some(activity_boundaries.clone()),
            on_spawn: Some(on_spawn),
        };
        match adapter.submit(request, self.on_exit.clone()).await {
            Ok(execution_ref) => {
                // Spawn hooks publish Runner ownership before persisting the identity; this
                // also covers adapters that do not call the hook before the post-submit write.
                // The Slot probe must not race the Runner callback with an unknown status.
                entry.set_runner_managed();
                let started_at_ms = crate::now_ms();
                if let Some(harness) = harness {
                    entry.seed_activity(ActivityTracker::new(
                        ActivityTailer::new(harness, ActivityCheckpoint::fresh())
                            .with_task_id(task_id.clone())
                            .with_boundaries(activity_boundaries),
                        events_path,
                    ));
                }
                if let Err(error) = blocking::update_record(
                    Arc::clone(&self.store),
                    task_id.clone(),
                    move |record| {
                        persist_spawn(record, execution_ref, None, started_at_ms, begin);
                    },
                )
                .await
                {
                    // The Harness was started, but its identity now exists only in memory. If
                    // this process exits before the end-of-handling event is saved, a restart
                    // cannot prove the group: the record stays without an `execution_ref`, the
                    // Slot stays occupied, and recovery reports it as uncertain rather than
                    // inventing a Finish or a cancellation answer.
                    tracing::warn!(
                        task = %task_id,
                        %error,
                        "execution reference was not saved; process identity is unproven after a restart"
                    );
                }
            }
            Err(error) => {
                // Registration already happened, so the claim stands. A spawn/launch
                // failure before any process existed is an abnormal zero-round failure; a
                // spawned process that ended during session open carries the Runner's
                // authoritative reason and exit status instead.
                let message = error.to_string();
                tracing::warn!(
                    task = %task_id,
                    kind = kind.as_str(),
                    %error,
                    "adapter submission failed after registration; converging handling"
                );
                match error {
                    AdapterError::Spawn { .. } => {
                        self.record_start_failure(&task_id, message).await;
                    }
                    AdapterError::Start {
                        reason,
                        exit_success,
                        start_failure,
                        ..
                    } => {
                        self.record_started_end(
                            &task_id,
                            message,
                            reason,
                            exit_success,
                            start_failure,
                        )
                        .await;
                    }
                }
                // No managed Runner exit callback was handed off on this failure path; release
                // probe deferral so an observed-gone group is still reconciled.
                entry.clear_runner_managed();
            }
        }
    }
}

/// Record the identity of a spawned process durably. The spawn hook calls this as soon as
/// the process exists, before the Adapter waits on a slow native Session open; the
/// post-submit fallback covers adapters that do not call it.
fn persist_spawn(
    record: &mut LocalTaskRecord,
    execution_ref: ExecutionRef,
    shim: Option<execution::ShimInfo>,
    started_at_ms: i64,
    begin: bool,
) {
    if record.execution_ref.is_none() {
        record.execution_ref = Some(execution_ref);
    }
    if let Some(shim) = shim {
        record.shim_socket.get_or_insert(shim.socket);
        record.shim_pid.get_or_insert(shim.pid);
    }
    record.started_at_ms.get_or_insert(started_at_ms);
    if begin && !record.rounds.iter().any(|round| round.number == 1) {
        record.lifecycle.enqueue(
            protocol::LifecycleEvent::Begin {
                round_number: 1,
                request_id: None,
            },
            started_at_ms,
        );
        record.rounds.push(execution::LocalRound {
            number: 1,
            started_at_ms,
            ended_at_ms: None,
            start_offset: None,
            end_offset: None,
            request_id: None,
            result_text: None,
            usage: None,
            tool_duration_ms: None,
            tool_call_count: None,
            tool_error_count: None,
            tool_observed_at_ms: None,
            result_pending: false,
            usage_pending: false,
            tool_pending: false,
        });
    }
}
