//! The post-registration half of Claim admission: resolve the native Session plan, build the
//! startup prompt, and submit exactly once — on a task of its own.
//!
//! Registration (`claims.rs`) stays on the session loop, so the single-claim and
//! never-run-twice rules are unchanged. What follows can take tens of seconds (a Codex
//! App Server open, a startup write, a bounded Session-root walk), which must never stop
//! heartbeats, cancellation or control. The Task's `admission` lock is held from before the
//! spawn until the execution identity is recorded or a start failure is saved, so a
//! `task.cancel` waits for a real execution to cancel instead of answering for nothing, and
//! drain waits for every in-flight admission before it cancels what still runs.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use myrlet_protocol::{AuthorizedSessionReuse, ExecutorKind, TaskDefinition, TaskId};
use myrlet_worker::{
    build_startup_prompt, ActivityCheckpoint, ActivityTailer, ExecutorAdapter, HarnessKind,
    NativeSessionStart, SubmitRequest,
};

use super::activity::ActivityTracker;
use super::blocking;
use super::registry::TaskEntry;
use super::session_reuse::{self, execution_home, session_is_busy, AdmissionPlan, SessionPlan};
use super::RuntimeCore;

/// Everything one registered Task needs to be launched.
pub(super) struct Launch {
    pub(super) task_id: TaskId,
    pub(super) task: TaskDefinition,
    pub(super) kind: ExecutorKind,
    pub(super) adapter: Arc<dyn ExecutorAdapter>,
    pub(super) task_dir: PathBuf,
    pub(super) events_path: PathBuf,
    pub(super) session_reuse: Option<AuthorizedSessionReuse>,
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
            session_reuse,
        } = launch;
        let entry = self.registry.entry(&task_id);
        let (hub_url, hub_ca_file) = {
            let state = self.state();
            (state.config.hub.clone(), state.config.hub_ca_file.clone())
        };
        let admission = self
            .admit_session(&task_id, kind, &task_dir, session_reuse)
            .await;
        if let SessionPlan::Failed { diagnostic } = &admission.session {
            tracing::warn!(task = %task_id, %diagnostic, "native Session admission failed");
            self.record_start_failure(&task_id, diagnostic.clone())
                .await;
            return;
        }
        let native_session = match &admission.session {
            SessionPlan::Restore { session_id } => NativeSessionStart::Restore {
                session_id: session_id.clone(),
            },
            _ => NativeSessionStart::Fresh,
        };
        let request = SubmitRequest {
            task_id: task_id.clone(),
            task,
            task_dir,
            executor_kind: kind,
            startup_prompt: String::new(),
            hub_url: Some(hub_url),
            hub_ca_file,
            native_session,
            previous_task: admission.previous_task,
        };
        // Compose the one byte-stable bootstrap exactly once, so every Harness receives the
        // same minimal prompt with this Task's registered ID.
        let startup_prompt = build_startup_prompt(&request);
        let request = SubmitRequest {
            startup_prompt,
            ..request
        };
        let started_at_ms = crate::now_ms();
        if let Err(error) = blocking::update_record(Arc::clone(&self.store), task_id.clone(), {
            move |record| record.started_at_ms = Some(started_at_ms)
        })
        .await
        {
            tracing::warn!(task = %task_id, %error, "observed start time was not saved");
        }
        if let Some(harness) = HarnessKind::for_kind(kind) {
            entry.seed_activity(ActivityTracker::new(
                ActivityTailer::new(harness, ActivityCheckpoint::fresh()),
                events_path,
            ));
        }
        entry.set_started_at(started_at_ms);
        match adapter.submit(request, self.on_exit.clone()).await {
            Ok(execution_ref) => {
                if let Err(error) = blocking::update_record(
                    Arc::clone(&self.store),
                    task_id.clone(),
                    move |record| record.execution_ref = Some(execution_ref),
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
                // Registration already happened, so the claim stands; this local start
                // failure is reported as the end of handling through the ordinary Finish
                // path, never as a fabricated success/failure verdict.
                tracing::warn!(
                    task = %task_id,
                    kind = kind.as_str(),
                    %error,
                    "adapter submission failed after registration; converging handling"
                );
                self.record_start_failure(&task_id, error.to_string()).await;
            }
        }
    }

    /// Resolve the authorized Session preference under one admission lock: the busy check
    /// and the durable recording of a restored Session must be atomic across Slots. The
    /// store read and the Session-root walk run on the blocking pool.
    async fn admit_session(
        &self,
        task_id: &TaskId,
        kind: ExecutorKind,
        task_dir: &std::path::Path,
        session_reuse: Option<AuthorizedSessionReuse>,
    ) -> AdmissionPlan {
        let _admission = self.session_admission.lock().await;
        let store = Arc::clone(&self.store);
        let session_root = self
            .state()
            .config
            .session_root(kind, execution_home().as_deref());
        let tasks_dir = self.home.worker_tasks_dir();
        let (id, dir) = (task_id.clone(), task_dir.to_path_buf());
        let planned = tokio::task::spawn_blocking(move || {
            let tasks = store.load_all();
            let reuse = session_reuse
                .as_ref()
                .map(|reuse| (reuse.session_id.as_str(), &reuse.session_source_task_id));
            let busy =
                reuse.is_some_and(|(session_id, _)| session_is_busy(&tasks, &id, kind, session_id));
            session_reuse::plan_admission(session_reuse::ReuseInput {
                kind,
                session_root: session_root.as_ref(),
                session_reuse: reuse,
                task_id: &id,
                task_dir: &dir,
                tasks_dir: &tasks_dir,
                busy,
            })
        })
        .await;
        let plan = match planned {
            Ok(plan) => plan,
            Err(error) => {
                return failed(format!(
                    "native Session admission did not complete: {error}"
                ));
            }
        };
        // Persist a restored Session before submitting so a concurrent or restarted admission
        // refuses it until this execution is observed ended. Without that record the
        // concurrency protection is gone, so the start fails instead.
        let SessionPlan::Restore { session_id } = &plan.session else {
            return plan;
        };
        let recorded = session_id.clone();
        let saved =
            blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
                record.native_session_id = Some(recorded)
            })
            .await;
        restore_recorded(
            plan,
            saved
                .map(|record| record.is_some())
                .map_err(|error| error.to_string()),
        )
    }
}

/// A Restore plan stands only once its Session is durably recorded for the Task.
pub(super) fn restore_recorded(plan: AdmissionPlan, saved: Result<bool, String>) -> AdmissionPlan {
    let SessionPlan::Restore { session_id } = &plan.session else {
        return plan;
    };
    let problem = match saved {
        Ok(true) => return plan,
        Ok(false) => "the Task record is gone".to_owned(),
        Err(error) => error,
    };
    AdmissionPlan {
        session: SessionPlan::Failed {
            diagnostic: format!(
                "native Session {session_id} could not be recorded before restoring it: {problem}"
            ),
        },
        previous_task: plan.previous_task,
    }
}

fn failed(diagnostic: String) -> AdmissionPlan {
    AdmissionPlan {
        session: SessionPlan::Failed { diagnostic },
        previous_task: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_restore_whose_session_was_not_recorded_is_a_start_failure() {
        let restore = || AdmissionPlan {
            session: SessionPlan::Restore {
                session_id: "s1".into(),
            },
            previous_task: None,
        };
        assert_eq!(restore_recorded(restore(), Ok(true)), restore());
        for saved in [Ok(false), Err("disk full".to_owned())] {
            let plan = restore_recorded(restore(), saved);
            assert!(
                matches!(&plan.session, SessionPlan::Failed { diagnostic } if diagnostic.contains("s1")),
                "{plan:?}"
            );
        }
        let fresh = AdmissionPlan {
            session: SessionPlan::Fresh,
            previous_task: None,
        };
        assert_eq!(restore_recorded(fresh.clone(), Err("x".into())), fresh);
    }
}
