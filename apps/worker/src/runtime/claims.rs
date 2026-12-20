//! Wakeup handling and Claim admission: pick a free Slot, register the Task durably, and
//! submit exactly once (the submission itself runs off the session loop, `admission.rs`).
//!
//! `hub.wakeup` is only a hint: it names a `taskId` and reserves nothing. The Worker picks
//! any locally free Slot and claims explicitly with `slotId`; the Hub resolves the Executor
//! kind from the Task's preference and this Worker's configured kinds, so the Worker leaves
//! `executorKind` to the Hub and adopts the kind in the committed reply.
//!
//! Claim attempt state lives in [`super::session_coordinator`]. A claim becomes `Attempting`
//! at the first poll of the reporter request — never at selection — and only when no token
//! is missing and drain has not won that race; until then it stays droppable.

use std::future::Future;
use std::io::Read;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use execution::LocalTaskRecord;
use protocol::{ClaimTaskRequest, ClaimTaskResponse, HubWakeupPayload, SlotId, TaskId};

use super::admission::Launch;
use super::blocking;
use super::context;
use super::session_coordinator::PendingClaim;
use super::{RuntimeCore, RuntimeError};

/// How a claim request ended before it was ever driven: drain dropped the never-polled claim.
enum ClaimDropped {
    Drain,
}

impl RuntimeCore {
    pub(super) async fn handle_wakeup(
        self: &Arc<Self>,
        wakeup: HubWakeupPayload,
    ) -> Result<(), RuntimeError> {
        // A draining Worker takes no new work: the wakeup hint reserves nothing, so
        // ignoring it simply lets another eligible Worker claim the Task.
        if self.shutting_down.load(Ordering::SeqCst) || self.session.is_draining() {
            return Ok(());
        }
        if self.session.connection_id().is_none() {
            return Ok(());
        }
        // The coordinator's pending claim already covers the "request outstanding" case.
        if self.session.has_pending_claim() {
            return Ok(());
        }
        // A Task already registered is never claimed again (a replayed hint).
        if self.store.get(&wakeup.task_id).is_some() {
            return Ok(());
        }
        let Some(slot_id) = self.select_slot() else {
            return Ok(());
        };
        self.session.install(PendingClaim::new(ClaimTaskRequest {
            task_id: wakeup.task_id,
            slot_id,
            executor_kind: None,
            capabilities: Vec::new(),
        }));
        self.retry_pending_claim().await
    }

    /// Only the WSS session drives claims. Until the Hub gives a definite answer, keep the
    /// original Task and Slot and retry with the current connection token.
    pub(super) async fn retry_pending_claim(self: &Arc<Self>) -> Result<(), RuntimeError> {
        // Select the attempt synchronously; whether it is actually sent is decided by the
        // first poll below.
        let Some(attempt) = self.session.begin_attempt() else {
            return Ok(());
        };
        let request = &attempt.request;
        let mut claim = std::pin::pin!(self.reporter.claim(Some(&attempt.connection_id), request));
        let mut first_poll = true;
        let response = std::future::poll_fn(|context| {
            // The first poll is the commit point: it either marks the claim `Attempting` or
            // drops it because drain began in between. A claim dropped here is never polled.
            if first_poll {
                first_poll = false;
                if !attempt.first_poll() {
                    return std::task::Poll::Ready(Err(ClaimDropped::Drain));
                }
            }
            claim.as_mut().poll(context).map(Ok)
        })
        .await;
        let response = match response {
            Ok(response) => response,
            Err(ClaimDropped::Drain) => return Ok(()),
        };
        match response {
            Ok(response) => self.admit_claim(response).await,
            Err(error)
                if error.is_retryable()
                    || matches!(error, worker_sdk::reporting::ReportError::Decode(_)) =>
            {
                self.session.mark_outcome_unknown();
                return Err(error.into());
            }
            Err(error @ worker_sdk::reporting::ReportError::StaleWrite(_)) => {
                self.session.mark_outcome_unknown();
                self.stale_write(&attempt.connection_id);
                return Err(error.into());
            }
            Err(error) if error.is_context_too_large() => {
                tracing::warn!(
                    %error,
                    task = %request.task_id,
                    "claim refused: the Task's complete Context exceeds the claim budget; \
                     shorten the Hub, Space, or Worker Prompt or edit the Task"
                );
                self.session.take_pending();
            }
            Err(error) => {
                tracing::warn!(%error, task = %request.task_id, "claim was refused");
                self.session.take_pending();
            }
        };
        Ok(())
    }

    /// Durably register the committed Task, then submit exactly once.
    async fn admit_claim(self: &Arc<Self>, response: ClaimTaskResponse) {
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

    /// Persist a post-registration start failure and append the closing lifecycle reports.
    ///
    /// No Harness received the startup prompt, so no Round began: a zero-round `terminated`
    /// report carries the readable diagnostic, followed by Finish. The Hub moves the Task to
    /// terminal `failed`; the Slot is released once observing the group gone or the Finish
    /// acknowledgement lands.
    pub(super) async fn record_start_failure(&self, task_id: &TaskId, message: String) {
        self.record_start_outcome(task_id, message, true).await;
    }

    /// Persist the end of a spawned process that failed during native Session open. An
    /// explicit rejected/unanswered/undelivered open (`start_failure`) or an authoritative
    /// abnormal natural exit (`terminated` with unsuccessful status) becomes a zero-round
    /// `terminated`; clean exits and whole-execution timeouts keep the ordinary path.
    pub(super) async fn record_started_end(
        &self,
        task_id: &TaskId,
        message: String,
        reason: protocol::RoundEndReason,
        exit_success: Option<bool>,
        start_failure: bool,
    ) {
        let failed = start_failure
            || (reason == protocol::RoundEndReason::Terminated && exit_success == Some(false));
        self.record_start_outcome(task_id, message, failed).await;
    }

    async fn record_start_outcome(&self, task_id: &TaskId, message: String, failed: bool) {
        let diagnostic = failed.then(|| {
            self.store
                .get(task_id)
                .map(|record| failure_diagnostic(&record, Some(&message)))
                .unwrap_or_else(|| bounded_head(&message, protocol::MAX_FAILURE_DIAGNOSTIC_BYTES))
        });
        let now = crate::now_ms();
        match blocking::update_record(Arc::clone(&self.store), task_id.clone(), move |record| {
            record.submit_error = Some(message);
            record.mark_finish_pending_at(now);
            record.group_observed_gone = true;
            if let Some(diagnostic) = diagnostic {
                record
                    .lifecycle
                    .enqueue(protocol::LifecycleEvent::Terminated { diagnostic }, now);
            }
            record
                .lifecycle
                .enqueue(protocol::LifecycleEvent::Finish, now);
        })
        .await
        {
            Ok(_) => {}
            Err(store_error) => tracing::warn!(
                task = %task_id,
                %store_error,
                "start-failure observation was not saved"
            ),
        }
        self.registry.entry(task_id).drop_activity();
    }

    /// A Hub-committed claim is not locally admitted yet. Drop the live token so the session
    /// loop reconnects with backoff and replays the preserved pending claim.
    fn retry_committed_admission(&self) {
        self.session.clear_connection();
        self.reconnect.notify_one();
    }

    /// The lowest free Slot within the current Slot count.
    ///
    /// Scale-down stops new claims while occupied Slots already meet or exceed the new
    /// count; existing Tasks drain naturally and release their Slots without being killed.
    fn select_slot(&self) -> Option<SlotId> {
        let slot_ids = self.slot_ids();
        if slot_ids.is_empty() {
            return None;
        }
        let occupied = self.store.occupied_slots();
        if occupied.len() >= slot_ids.len() {
            return None;
        }
        slot_ids.into_iter().find(|id| !occupied.contains(id))
    }
}

/// Build a bounded readable failure diagnostic from the Harness stderr head and a local
/// observation. Stderr is primary; the local message is appended when room remains.
pub(super) fn failure_diagnostic(record: &LocalTaskRecord, message: Option<&str>) -> String {
    let stderr = stderr_head(record).unwrap_or_default();
    let message = message.unwrap_or("").trim();
    let mut diagnostic = String::new();
    if !stderr.is_empty() {
        diagnostic.push_str(&stderr);
        if !message.is_empty() {
            diagnostic.push_str("\n\n");
            diagnostic.push_str(message);
        }
    } else if !message.is_empty() {
        diagnostic.push_str(message);
    } else {
        diagnostic.push_str("the Harness exited abnormally before Round 1 started");
    }
    bounded_head(&diagnostic, protocol::MAX_FAILURE_DIAGNOSTIC_BYTES)
}

/// Read at most the first bounded stderr bytes from the private Task directory.
fn stderr_head(record: &LocalTaskRecord) -> Option<String> {
    let file = protocol::open_private_read(&record.stderr_path()).ok()?;
    let mut bytes = Vec::new();
    file.take(protocol::MAX_FAILURE_DIAGNOSTIC_BYTES as u64)
        .read_to_end(&mut bytes)
        .ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

/// Keep the leading UTF-8-safe bytes up to `limit`.
fn bounded_head(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record_with_stderr(bytes: &[u8]) -> (tempfile::TempDir, LocalTaskRecord) {
        let directory = tempfile::tempdir().expect("temp dir");
        let task_dir = directory.path().join("task");
        protocol::ensure_private_dir(&task_dir).expect("private task dir");
        let record = LocalTaskRecord::new(
            TaskId::parse("R1DX502S605EFK24").expect("task id"),
            SlotId::new("slot-1"),
            protocol::ExecutorKind::Process,
            task_dir,
        );
        protocol::write_private_file_atomic(&record.stderr_path(), bytes).expect("stderr");
        (directory, record)
    }

    #[test]
    fn failure_diagnostic_is_valid_utf8_when_truncation_splits_a_character() {
        let mut bytes = vec![b'a'; protocol::MAX_FAILURE_DIAGNOSTIC_BYTES - 1];
        bytes.extend_from_slice("é".as_bytes());
        bytes.extend_from_slice(b"tail");
        let (_directory, record) = record_with_stderr(&bytes);

        let diagnostic = failure_diagnostic(&record, Some("message"));
        assert!(diagnostic.len() <= protocol::MAX_FAILURE_DIAGNOSTIC_BYTES);
        assert!(std::str::from_utf8(diagnostic.as_bytes()).is_ok());
        assert!(diagnostic.starts_with('a'));
    }

    #[test]
    fn failure_diagnostic_is_valid_utf8_and_bounded_for_invalid_stderr_bytes() {
        let bytes = vec![0xff; protocol::MAX_FAILURE_DIAGNOSTIC_BYTES];
        let (_directory, record) = record_with_stderr(&bytes);

        let diagnostic = failure_diagnostic(&record, Some("message"));
        assert!(diagnostic.len() <= protocol::MAX_FAILURE_DIAGNOSTIC_BYTES);
        assert!(std::str::from_utf8(diagnostic.as_bytes()).is_ok());
        assert!(diagnostic.contains('\u{fffd}'));
    }
}
