//! Post-claim admission: durably register the committed Task and submit it exactly once.

use std::sync::Arc;

use execution::LocalTaskRecord;
use protocol::ClaimTaskResponse;

use super::super::admission::Launch;
use super::super::{blocking, context, RuntimeCore};

impl RuntimeCore {
    /// Durably register the committed Task, then submit exactly once.
    pub(super) async fn admit_claim(self: &Arc<Self>, response: ClaimTaskResponse) {
        let ClaimTaskResponse {
            task_id,
            slot_id,
            executor_kind: kind,
            task,
            context,
        } = response;
        let Some(pending_request) = self.session.pending_admission() else {
            tracing::warn!(task = %task_id, "committed claim has no pending admission");
            return;
        };
        if pending_request.task_id != task_id || pending_request.slot_id != slot_id {
            tracing::warn!(
                task = %task_id,
                pending = %pending_request.task_id,
                "committed claim reply does not match the pending Task"
            );
            self.session.mark_outcome_unknown();
            self.retry_committed_admission();
            return;
        }
        let selected_key = self.select_executor_key(kind, &task);
        let adapter = selected_key
            .as_ref()
            .and_then(|key| self.adapter_for_key(key));
        let task_dir =
            match blocking::prepare_task_dir(Arc::clone(&self.store), task_id.clone()).await {
                Ok(dir) => dir,
                Err(error) => {
                    tracing::warn!(%error, task = %task_id, "task directory is unusable");
                    self.retry_committed_admission();
                    return;
                }
            };
        let mut record = LocalTaskRecord::new(task_id.clone(), slot_id, kind, task_dir.clone());
        record.executor_name = selected_key.as_ref().and_then(|key| key.name.clone());
        record.claim_context_snapshot = Some(context);
        record.task_definition = Some(task.clone());
        let events_path = record.events_path();
        // The claim is already committed at the Hub, so registration before submission is
        // what makes a replayed claim reply safe: a known `taskId` is never run twice.
        match blocking::register_record(Arc::clone(&self.store), record).await {
            Ok(true) => {}
            Ok(false) => {
                tracing::debug!(task = %task_id, "replayed claim reply ignored");
                self.session.take_pending();
                return;
            }
            Err(error) => {
                tracing::warn!(%error, task = %task_id, "task could not be registered");
                self.retry_committed_admission();
                return;
            }
        }
        // Registration is durable, so replay is no longer needed: a later replayed claim reply
        // finds the local Task and cannot launch a second execution.
        self.session.take_pending();
        let Some(adapter) = adapter else {
            let label = selected_key
                .as_ref()
                .map(|key| match &key.name {
                    Some(name) => format!("{} ({name})", key.kind.as_str()),
                    None => key.kind.as_str().to_owned(),
                })
                .unwrap_or_else(|| kind.as_str().to_owned());
            tracing::warn!(
                task = %task_id,
                executor = %label,
                "committed executor is absent from the claim-time adapter snapshot"
            );
            self.record_start_failure(
                &task_id,
                format!("executor {label} was not advertised when the claim was sent"),
            )
            .await;
            return;
        };
        let entry = self.registry.entry(&task_id);
        entry.set_adapter(Arc::clone(&adapter));
        // Render the complete Context once before launching anything.
        let complete = match self.store.get(&task_id) {
            Some(record) => context::build_context(&record),
            None => Err("the registered Task record disappeared".to_string()),
        };
        let complete =
            complete.and_then(|context| context::context_fits(&context).map(|()| context));
        if let Err(diagnostic) = complete {
            tracing::warn!(task = %task_id, %diagnostic, "complete Context does not fit");
            self.record_start_failure(&task_id, diagnostic).await;
            return;
        }
        self.spawn_launch(
            &entry,
            Launch {
                task_id,
                task,
                kind,
                adapter,
                task_dir,
                events_path,
            },
        )
        .await;
    }
}
