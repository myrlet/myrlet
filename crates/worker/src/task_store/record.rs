//! Durable per-Task record and the state transitions it permits.

use crate::activity::tail::ActivityCheckpoint;
use crate::progress_watch::ProgressSnapshot;
use crate::task_store::TaskPaths;
use myrlet_protocol::CancelState;
use myrlet_protocol::ClaimContextSnapshot;
use myrlet_protocol::ExecutorKind;
use myrlet_protocol::TaskDefinition;
use myrlet_protocol::{
    ExecutionRef, SlotId, TaskId, TASK_ARCHIVE_AFTER_TERMINAL_MS,
    TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS,
};
use myrlet_protocol::{ProgressFileDocument, ProgressReportRequest};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// One Progress write the Worker has decided to send and not yet had acknowledged.
///
/// The intent stores the whole normalized report, so a replay after a lost acknowledgement or
/// a Worker restart sends exactly the same body under the same `observedAtMs` without
/// depending on the current `progress.json`. A newer valid snapshot from the file supersedes
/// it with a newer stamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingProgress {
    pub observed_at_ms: i64,
    /// Lowercase hex SHA-256 of the canonical report encoding.
    pub sha256: String,
    /// Canonical known-field report to send.
    pub report: ProgressFileDocument,
}

impl PendingProgress {
    /// Build the durable intent for one validated snapshot at a fixed stamp.
    pub fn new(observed_at_ms: i64, snapshot: &ProgressSnapshot) -> Self {
        Self {
            observed_at_ms,
            sha256: snapshot.sha256.clone(),
            report: snapshot.document.clone(),
        }
    }

    /// The HTTP report this intent sends: the exact stored report under its stored stamp.
    pub fn report(&self) -> ProgressReportRequest {
        ProgressReportRequest {
            observed_at_ms: self.observed_at_ms,
            report: self.report.clone(),
        }
    }
}

/// One Result write the Worker has decided to send and not yet had acknowledged.
///
/// The intent stores the exact body (`text`, and the digest of that text) under the exact
/// `observedAtMs` so a replay after a crash, a lost acknowledgement, or a Worker restart
/// sends byte-identical content instead of inventing a newer stamp. A crash after the Hub
/// committed but before the local acknowledgement therefore replays the same intent (an
/// idempotent duplicate) rather than letting a stale local hash skip a needed write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingResult {
    pub observed_at_ms: i64,
    /// Lowercase hex SHA-256 of `text`; `None` means the intent clears the Hub copy.
    pub sha256: Option<String>,
    /// The exact body to replay (`None` states that there is no Result).
    pub text: Option<String>,
}

impl PendingResult {
    /// Build the durable intent for one Result body at a fixed stamp.
    pub fn new(observed_at_ms: i64, text: Option<String>) -> Self {
        Self {
            observed_at_ms,
            sha256: text.as_deref().map(myrlet_protocol::result_sha256),
            text,
        }
    }

    /// Whether this intent already carries the content with `sha256` (`None` = no Result).
    pub fn matches(&self, sha256: Option<&str>) -> bool {
        self.sha256.as_deref() == sha256
    }
}

/// Where the local Finish report is: still owed to the Hub, or acknowledged.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FinishState {
    /// Local handling ended; the Finish report is still outstanding.
    Pending,
    /// The Hub accepted the Finish.
    Acked,
}

/// The one cancel answer recorded for a Task, whether it was already sent, and why.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CancelReport {
    pub state: CancelState,
    pub reason: Option<String>,
    /// The Hub stored this answer.
    pub acked: bool,
}

/// One explicitly registered Artifact staged locally until the Hub confirms it.
///
/// The staged copy is a private snapshot of the Harness file, so restart recovery never
/// depends on the original source path. It is released only after Hub confirmation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingArtifact {
    pub artifact_id: String,
    /// Original display filename; never a path.
    pub name: String,
    pub media_type: Option<String>,
    pub size_bytes: u64,
    /// Lowercase hex SHA-256 of the staged bytes.
    pub sha256: String,
    /// `worker/tasks/<taskId>/artifacts/<artifactId>`.
    pub staged_path: PathBuf,
    /// The Hub verified and published the Artifact; the staged copy may be released.
    pub confirmed: bool,
    /// A removal was requested and still owes a Hub DELETE.
    pub remove_pending: bool,
}

/// One explicitly registered Link, retained until the Hub acknowledges its metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingLink {
    pub link_id: String,
    pub title: Option<String>,
    pub url: String,
    /// The Hub stored this Link.
    pub registered: bool,
    /// A removal was requested and still owes a Hub DELETE.
    pub remove_pending: bool,
}

/// One locally retained Task: durable correlation, pending report intent, and the last
/// content hashes and Activity offset reconciled with the Hub.
///
/// The Worker is the Task's single Progress, Result, and Activity writer, so the record
/// keeps only "what the Hub last confirmed", never a revision or a history. Archive upload
/// progress is not persisted: the Hub owns the acknowledged compressed prefix, and the
/// Worker just remembers whether the Hub confirmed the archive.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalTaskRecord {
    pub task_id: TaskId,
    pub slot_id: SlotId,
    pub executor_kind: ExecutorKind,
    /// `worker/tasks/<taskId>/`; the Harness writes `progress.json` and `result.md` here.
    pub task_dir: PathBuf,
    /// Durable identity of the submitted Harness process group.
    pub execution_ref: Option<ExecutionRef>,
    /// `None` until local handling ends; then either owed (`Pending`) or accepted (`Acked`).
    pub finish: Option<FinishState>,
    /// The Worker itself observed the original process group disappear, so its Slot may be
    /// reused even before the Finish is acknowledged.
    pub group_observed_gone: bool,
    /// SHA-256 of the Result text the Hub confirmed; `None` means "Hub holds no Result".
    pub result_acked_sha256: Option<String>,
    /// The exact Result body persisted **before** sending. It is cleared only in the same
    /// durable write that records the confirmed digest, so a crash in between replays it.
    pub result_pending: Option<PendingResult>,
    /// SHA-256 of the Progress snapshot the Hub confirmed.
    pub progress_acked_sha256: Option<String>,
    /// The observation stamp and digest persisted **before** sending, so a lost
    /// acknowledgement replays byte-identically. Advanced only on a newer snapshot.
    pub progress_pending: Option<PendingProgress>,
    /// Highest `observedAtMs` already persisted for a Progress write.
    pub last_progress_observed_ms: Option<i64>,
    /// Highest `observedAtMs` already used for a Result report; the Hub rejects regressions.
    pub last_result_observed_ms: Option<i64>,
    /// Backend cancel answer (and optional reason) kept until acknowledged.
    pub cancel: Option<CancelReport>,
    /// Durable Activity progress: accepted byte offset, next free `seq`, unresolved tool
    /// calls, and run facts. Persisted after every accepted upload so a restart resumes
    /// without reusing a `seq` or losing a pending tool completion.
    pub activity: ActivityCheckpoint,
    /// Whether the Hub verified and confirmed the exact Harness stdout archive. The local
    /// directory is retained until this becomes true.
    pub archive_confirmed: bool,
    /// Explicitly registered Artifacts still owed to the Hub.
    #[serde(default)]
    pub deliverable_artifacts: Vec<PendingArtifact>,
    /// Explicitly registered Links still owed to the Hub.
    #[serde(default)]
    pub deliverable_links: Vec<PendingLink>,
    /// The three scoped Prompt texts captured by the first committed claim. The
    /// execution-local CLI reads this snapshot; it never follows later Prompt edits.
    pub claim_context_snapshot: Option<ClaimContextSnapshot>,
    /// The `TaskDefinition` captured with the claim, stored beside the snapshot so the
    /// execution-local Context is complete and immutable without the Hub.
    pub task_definition: Option<TaskDefinition>,
    /// Why the local Adapter could not start the Harness, kept for diagnosis. The Task is
    /// still converged through the ordinary Finish report; this is an observation, never a
    /// success/failure verdict.
    pub submit_error: Option<String>,
    /// When this Task's local handling reached its terminal report. Used only as a local
    /// probe gate; it never decides cleanup by itself.
    pub terminal_at_ms: Option<i64>,
    /// The Hub's authoritative archive stamp, persisted so cleanup survives a restart.
    ///
    /// `None` until the Worker reads it from the Hub. A Task whose directory may be removed
    /// must carry this stamp; local terminal time is never used as a fallback.
    #[serde(default)]
    pub archived_at_ms: Option<i64>,
    /// When the Worker spawned the Harness, observed locally at submit time. Persisted so a
    /// recovered Task still reports its real start instead of `startedAtMs: None`.
    pub started_at_ms: Option<i64>,
    /// When the Worker observed local handling end (exit, group gone, or start failure),
    /// persisted so the run record's `endedAtMs` never reflects a later upload attempt.
    pub ended_at_ms: Option<i64>,
    /// The native Session this execution restored, recorded before launch so concurrent
    /// local admission to the same Session is refused until this execution is observed
    /// ended. A fresh Session's actual ID arrives through the Activity run facts.
    #[serde(default)]
    pub native_session_id: Option<String>,
    /// Worker-clock deadline of the active bounded interactive wait (paused), persisted
    /// before the wait is exposed. A restart or Hub reconnect never extends it.
    #[serde(default)]
    pub interactive_wait_deadline_ms: Option<i64>,
}

impl LocalTaskRecord {
    /// A freshly claimed Task with nothing executed or reported yet.
    pub fn new(
        task_id: TaskId,
        slot_id: SlotId,
        executor_kind: ExecutorKind,
        task_dir: PathBuf,
    ) -> Self {
        Self {
            task_id,
            slot_id,
            executor_kind,
            task_dir,
            execution_ref: None,
            finish: None,
            group_observed_gone: false,
            result_acked_sha256: None,
            result_pending: None,
            progress_acked_sha256: None,
            progress_pending: None,
            last_progress_observed_ms: None,
            last_result_observed_ms: None,
            cancel: None,
            activity: ActivityCheckpoint::fresh(),
            archive_confirmed: false,
            deliverable_artifacts: Vec::new(),
            deliverable_links: Vec::new(),
            claim_context_snapshot: None,
            task_definition: None,
            submit_error: None,
            terminal_at_ms: None,
            archived_at_ms: None,
            started_at_ms: None,
            ended_at_ms: None,
            native_session_id: None,
            interactive_wait_deadline_ms: None,
        }
    }

    /// Harness-authored Progress file.
    pub fn progress_path(&self) -> PathBuf {
        TaskPaths::new(&self.task_dir).progress_path()
    }

    /// Harness-authored Markdown Result file.
    pub fn result_path(&self) -> PathBuf {
        TaskPaths::new(&self.task_dir).result_path()
    }

    /// Captured Harness stdout.
    pub fn events_path(&self) -> PathBuf {
        TaskPaths::new(&self.task_dir).events_path()
    }

    /// Captured Harness stderr.
    pub fn stderr_path(&self) -> PathBuf {
        TaskPaths::new(&self.task_dir).stderr_path()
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
    ///
    /// The timestamp is the moment the Worker saw the Harness end, not the moment a later
    /// upload attempt happens to run, so a retried or post-restart Activity upload still
    /// reports the observed run window.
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

    /// Whether nothing is still owed to the Hub for this Task: the Finish is acknowledged
    /// and no Progress intent, Result intent, Deliverable operation, or unacked cancel
    /// remains. Only a settled Task may be pruned, so a running, recovering, or
    /// still-reporting Task directory is never removed.
    pub fn settled(&self) -> bool {
        self.finish_acked()
            && self.progress_pending.is_none()
            && self.result_pending.is_none()
            && self.cancel.as_ref().is_none_or(|cancel| cancel.acked)
            && self.deliverable_settled()
    }

    /// Whether every Deliverable operation is acknowledged and no staged copy remains owed.
    ///
    /// An unconfirmed Artifact or unregistered Link blocks pruning, and so does a pending
    /// removal: the Hub has not yet confirmed that the entry is gone.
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

    /// Whether the archive no longer blocks local pruning. A required archive that was never
    /// confirmed keeps the directory even after a permanent delivery failure.
    pub fn archive_settled(&self) -> bool {
        !self.archive_required() || self.archive_confirmed
    }

    /// Whether the Hub's archive stamp is old enough to remove the local runtime directory.
    ///
    /// This is the only cleanup clock: a Task without the Hub's `archived_at_ms` is never due,
    /// so a missing stamp always defers cleanup instead of falling back to local time.
    pub fn cleanup_due(&self, now_ms: i64) -> bool {
        self.archived_at_ms.is_some_and(|archived_at_ms| {
            now_ms >= archived_at_ms.saturating_add(TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS)
        })
    }

    /// Whether it is time to ask the Hub for this Task's archive stamp.
    ///
    /// The local terminal stamp is only a cheap lower bound on when the Hub can have marked
    /// the Task Archived; the cleanup decision itself uses only the Hub's `archived_at_ms`.
    /// A record without the local stamp is probed immediately.
    pub fn archive_probe_due(&self, now_ms: i64) -> bool {
        self.archived_at_ms.is_none()
            && self.terminal_at_ms.is_none_or(|terminal_at_ms| {
                now_ms >= terminal_at_ms.saturating_add(TASK_ARCHIVE_AFTER_TERMINAL_MS)
            })
    }
}
