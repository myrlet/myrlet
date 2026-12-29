//! Background reconciliation: Progress polls, Result polls, Activity uploads, and the
//! ordered lifecycle drain that ends with Finish. Each report is independent, waits for a
//! live connection token, and never writes a Harness-owned file.
//!
//! **Ordering boundary.** The serialized driver checkpoints each lifecycle transition
//! locally (`lifecycle.rs`) and only then acknowledges it. This module submits those
//! already-durable reports in order: the head of the queue only, one receipt at a time, so
//! the Hub can never observe a gap, a stale sequence, or a Finish before its Round settles.
//!
//! The module is split by responsibility: [`finalize`] owns end-of-handling settlement and
//! Finish, [`round_facts`] owns independent Round Result/Usage/tool-metric uploads,
//! [`activity`] owns bounded Activity upload and checkpoints, and this module owns the report
//! loop and per-Task reconciliation ordering.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use futures::{stream, StreamExt};
use protocol::{LifecycleEvent, RoundEndReason, TaskId};

use super::lifecycle::Flush;
use super::{RuntimeCore, PROGRESS_FALLBACK_POLL, REPORT_POLL};

mod activity;
mod finalize;
mod round_facts;

impl RuntimeCore {
    /// A bounded pass over live and unsettled Tasks, independent of WSS.
    pub(in crate::runtime) async fn run_report_loop(self: Arc<Self>) {
        let mut ticker = tokio::time::interval(REPORT_POLL);
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut progress_ticker = tokio::time::interval(PROGRESS_FALLBACK_POLL);
        progress_ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        // The first interval tick is immediate; keep Progress on its own slower cadence.
        progress_ticker.tick().await;
        loop {
            tokio::select! {
                _ = ticker.tick() => {
                    if self.session.connection_id().is_none() {
                        continue;
                    }
                    let core = &self;
                    stream::iter(self.store.work_ids()).for_each_concurrent(4, |id| async move {
                        core.reconcile_task(&id).await;
                    }).await;
                }
                _ = progress_ticker.tick() => {
                    if self.session.connection_id().is_none() {
                        continue;
                    }
                    // One read per live Task per tick inside reconciliation: a durable intent
                    // replays, a changed file sends, and an unchanged one writes nothing.
                    for task_id in self.store.work_ids() {
                        if self.store.get(&task_id).is_none_or(|r| {
                            r.finish_acknowledged_or_owed() || r.open_round().is_none()
                        }) {
                            continue;
                        }
                        let outcome = self.reconcile_progress(&task_id).await;
                        outcome.log(&task_id);
                    }
                }
            }
        }
    }

    /// The shared lock, connection, and record lookup for one reconciliation pass.
    async fn reconcile_task(&self, task_id: &TaskId) {
        // A shutdown makes no new Hub report: the drain records what it observed locally and
        // the process exits without fabricating a Finish, even if a connection token is still
        // present while the socket closes.
        if self.shutting_down.load(Ordering::SeqCst) {
            return;
        }
        let entry = self.registry.entry(task_id);
        let _guard = entry.reconcile.lock().await;
        let Some(connection_id) = self.session.connection_id() else {
            return;
        };
        let Some(record) = self.store.get(task_id) else {
            return;
        };
        if record.finish_acked() {
            entry.drop_activity();
        }
        if record.settled() {
            return;
        }
        let ended = record.finish_pending();
        if ended && !record.finish_acknowledged_or_owed() {
            self.conclude_handling(task_id, RoundEndReason::Terminated, None)
                .await;
        }
        // Establish Round identity before sending observations that reference it.
        // Drain all currently queued transitions even for a live, reconnected Task.
        // Lifecycle reporting must not gate Activity. A failed or deferred head is left
        // for the next poll; Activity and Round facts still run.
        let lifecycle_head = async {
            // A finished Task has one drainer below. Two loops posting the same queue can
            // send Settle before Progress is read.
            if ended {
                return;
            }
            while self.store.get(task_id).is_some_and(|record| {
                record
                    .lifecycle
                    .head()
                    .is_some_and(|head| !matches!(head.event, LifecycleEvent::Finish))
            }) {
                self.publish_progress_before_settle(task_id).await;
                if !matches!(self.flush_lifecycle(task_id).await, Flush::Accepted) {
                    break;
                }
            }
        };
        let activity = async {
            // The last bounded window may take multiple uploads. Unavailable
            // telemetry never holds Finish indefinitely or delays Result.
            for _ in 0..if ended { 8 } else { 1 } {
                if self.upload_activity(&entry, &record, &connection_id).await {
                    break;
                }
            }
        };
        // The local Finish acknowledgment is persisted only after both final file observation
        // attempts. Result intent persistence happens here without a Hub upload, so a torn
        // final read is retried within its cutoff without making Finish wait on the network.
        let (files_observed, files_observed_rx) = tokio::sync::oneshot::channel();
        let files = async {
            let mut finish_ready = true;
            if !record.finish_acked() || record.result_pending.is_some() {
                finish_ready = self.sync_result(&record, &connection_id).await;
            }
            if record.open_round().is_some() && record.progress_pending().is_some() {
                self.reconcile_progress_locked(task_id).await.log(task_id);
            }
            let _ = files_observed.send(finish_ready);
        };
        let lifecycle = async {
            if !ended {
                return false;
            }
            // Do not persist the accepted Finish before those final observations are durable.
            // A failed final Result intent save holds only the local acknowledgment; the Hub
            // upload remains independent.
            let finish_ready = files_observed_rx.await.unwrap_or(false);
            self.drain_lifecycle(task_id, finish_ready).await
        };
        let round_facts = async {
            self.flush_round_facts(task_id, &connection_id).await;
        };
        let ((), acknowledged, (), ()) = tokio::join!(lifecycle_head, lifecycle, activity, files);
        round_facts.await;
        if acknowledged {
            entry.drop_activity();
        }
    }

    /// Submit the ordered lifecycle queue until it is drained, offline, or deferred.
    ///
    /// Returns `true` only when the queue is empty and the reported Finish was acknowledged,
    /// so the caller can release the Activity tracker. When `allow_finish` is false the
    /// queue drains through Settle but stops before Finish, so the local Finish
    /// acknowledgment waits for a final Result intent to be durably saved.
    async fn drain_lifecycle(&self, task_id: &TaskId, allow_finish: bool) -> bool {
        loop {
            let head_is_finish = self.store.get(task_id).is_some_and(|record| {
                record
                    .lifecycle
                    .head()
                    .is_some_and(|head| matches!(head.event, LifecycleEvent::Finish))
            });
            if head_is_finish && !allow_finish {
                return false;
            }
            self.publish_progress_before_settle(task_id).await;
            match self.flush_lifecycle(task_id).await {
                Flush::Drained => break,
                Flush::Accepted => continue,
                Flush::Deferred | Flush::Offline | Flush::Stale | Flush::NoTask => return false,
            }
        }
        let Some(record) = self.store.get(task_id) else {
            return false;
        };
        record.finish_acked()
    }

    /// Post the current Round's Progress before the queued Settle.
    ///
    /// The Hub accepts Progress only while that Round is still open. The file is read here,
    /// after Begin has been acknowledged and before Settle is posted. A missing or rejected
    /// file does not delay Settle or Finish.
    async fn publish_progress_before_settle(&self, task_id: &TaskId) {
        let Some(round) = self.store.get(task_id).and_then(|record| {
            record.lifecycle.head().and_then(|head| match &head.event {
                LifecycleEvent::Settle { round_number, .. } => Some(*round_number),
                _ => None,
            })
        }) else {
            return;
        };
        self.reconcile_round_progress(task_id, round, false)
            .await
            .log(task_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::symlink;

    use axum::{extract::Path, http::StatusCode, routing::post, Json, Router};
    use execution::{LocalTaskRecord, WorkerConfig};
    use protocol::{
        ensure_private_dir, write_private_file_atomic, ExecutorKind, LifecycleEvent, MyrletHome,
        SlotId, WorkerId,
    };
    use serde_json::{json, Value};
    use worker_sdk::credentials::WorkerCredentials;

    use crate::runtime::WorkerRuntime;

    async fn lifecycle_receipt(
        Path(task_id): Path<String>,
        Json(report): Json<Value>,
    ) -> Json<Value> {
        Json(json!({
            "taskId": task_id,
            "seq": report["seq"],
            "duplicate": false,
        }))
    }

    async fn activity_receipt(Path(task_id): Path<String>) -> Json<Value> {
        Json(json!({
            "taskId": task_id,
            "stored": 1,
            "changed": true,
        }))
    }

    async fn unavailable_round_fact() -> StatusCode {
        StatusCode::SERVICE_UNAVAILABLE
    }

    #[tokio::test]
    #[cfg(unix)]
    async fn finish_acknowledgement_releases_an_undrained_activity_tracker() {
        let app = Router::new()
            .route(
                "/v1/worker/tasks/:task_id/lifecycle",
                post(lifecycle_receipt),
            )
            .route("/v1/worker/tasks/:task_id/activity", post(activity_receipt))
            .route(
                "/v1/worker/tasks/:task_id/rounds/:number/result",
                post(unavailable_round_fact),
            );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stub Hub");
        let hub_url = format!("http://{}", listener.local_addr().expect("stub address"));
        let server = tokio::spawn(async move {
            axum::serve(listener, app).await.expect("serve stub Hub");
        });

        let directory = tempfile::tempdir().expect("temp dir");
        let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
        ensure_private_dir(&home.worker_dir()).expect("worker dir");
        let yaml = format!(
            "hub: {hub_url}\nslots: 1\nexecutors:\n  - kind: claude\n    path: /bin/true\n"
        );
        write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("config");
        let config = WorkerConfig::load(&home.worker_config()).expect("load config");
        let credentials = WorkerCredentials {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            credential: "credential".to_owned(),
        };
        let runtime = WorkerRuntime::new(home.clone(), config, credentials).expect("runtime");
        let core = Arc::clone(&runtime.core);

        let task_id = TaskId::new("0000000000000001").unwrap();
        let task_dir = home.worker_tasks_dir().join(task_id.as_str());
        ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
        ensure_private_dir(&task_dir).expect("task dir");
        let event =
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"one item"}]}}"#;
        write_private_file_atomic(
            &task_dir.join("events.jsonl"),
            format!("{event}\n").as_bytes(),
        )
        .expect("events");
        // Recovery starts from a valid checkpoint. Swap it for a symlink before reconciliation
        // so the atomic save fails and the tracker keeps its accepted final upload pending.
        let checkpoint = home.worker_dir().join("checkpoint.json");
        execution::save_activity_checkpoint(&checkpoint, &execution::ActivityCheckpoint::fresh())
            .expect("checkpoint");
        let activity_path = task_dir.join("activity.json");
        execution::save_activity_checkpoint(
            &activity_path,
            &execution::ActivityCheckpoint::fresh(),
        )
        .expect("initial checkpoint");

        let mut record = LocalTaskRecord::new(
            task_id.clone(),
            SlotId::new("slot-1"),
            ExecutorKind::Claude,
            task_dir,
        );
        record.mark_finish_pending_at(1);
        let mut round = execution::LocalRound::new(1, 1);
        round.ended_at_ms = Some(1);
        round.result_text = Some("final result".to_owned());
        round.result_pending = true;
        record.rounds.push(round);
        record.group_observed_gone = true;
        record.archive_confirmed = true;
        record.archived_at_ms = Some(1);
        record.lifecycle.enqueue(LifecycleEvent::Finish, 1);
        core.store
            .register_if_absent(record)
            .expect("register task");

        core.clone().recover().await;
        let entry = core.registry.get(&task_id).expect("recovered Task entry");
        assert!(
            !entry.activity_drained(),
            "the recovered tracker still owes its final Activity upload"
        );
        std::fs::remove_file(&activity_path).expect("remove initial checkpoint");
        symlink(&checkpoint, &activity_path).expect("checkpoint symlink");

        core.session.set_connection("connection".to_owned());
        core.reconcile_task(&task_id).await;

        let stored = core.store.get(&task_id).expect("stored Task");
        assert!(stored.finish_acked(), "Finish was acknowledged");
        assert!(
            stored.terminal_at_ms.is_some(),
            "the lifecycle acknowledgement records the terminal stamp"
        );
        assert!(
            stored.rounds.iter().any(|round| round.result_pending),
            "the final Round fact remains owed during this pass"
        );
        assert!(
            !stored.settled(),
            "the Task stays unsettled while the Round fact remains pending"
        );
        assert!(
            entry.activity_drained(),
            "Finish acknowledgement releases the undrained tracker even when another fact remains pending"
        );
        assert!(
            stored.cleanup_due(crate::now_ms()),
            "the archived Task is already past the cleanup window"
        );
        core.store
            .update(&task_id, |record| {
                for round in &mut record.rounds {
                    round.result_pending = false;
                }
            })
            .expect("clear pending Round fact");
        let stored = core.store.get(&task_id).expect("stored Task");
        assert!(
            stored.settled() && stored.archive_settled() && stored.cleanup_due(crate::now_ms()),
            "once the Round fact clears, every non-Activity cleanup gate is satisfied"
        );
        assert!(
            entry.activity_drained(),
            "the maintenance sweep is no longer pinned by Activity"
        );

        server.abort();
    }
}
