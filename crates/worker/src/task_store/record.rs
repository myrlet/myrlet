//! Durable per-Task record and the state transitions it permits.
//!
//! The record is **versioned** (`storage.md#worker-per-task-directory-and-taskjson`): a
//! record written by any other layout is rejected instead of guessed at. It carries the
//! ordered durable lifecycle queue (`lifecycle`), the Task-local Round facts, the pending
//! Task Result intent, the backend cancel answer, the per-Round Progress state, and the
//! Activity checkpoint.

use crate::progress_watch::ProgressSnapshot;
use crate::task_store::TaskPaths;
use protocol::CancelState;
use protocol::ClaimContextSnapshot;
use protocol::ExecutorKind;
use protocol::LifecycleEvent;
use protocol::LifecycleReport;
use protocol::TaskDefinition;
use protocol::{
    ExecutionRef, SlotId, TaskId, TASK_ARCHIVE_AFTER_TERMINAL_MS,
    TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS,
};
use protocol::{ProgressFileDocument, ProgressReportRequest};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// Current on-disk record layout. Any other value is rejected.
pub const RECORD_VERSION: u32 = 3;

/// One Progress write the Worker has decided to send and not yet had acknowledged.
///
/// Progress is Round-scoped: the report names the Round it belongs to. The intent stores the
/// whole normalized report, so a replay after a lost acknowledgement or a Worker restart sends
/// exactly the same body under the same `observedAtMs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingProgress {
    pub round_number: u32,
    pub observed_at_ms: i64,
    /// Lowercase hex SHA-256 of the canonical report encoding.
    pub sha256: String,
    /// Canonical known-field report to send.
    pub report: ProgressFileDocument,
}

impl PendingProgress {
    /// Build the durable intent for one validated snapshot at a fixed stamp.
    pub fn new(round_number: u32, observed_at_ms: i64, snapshot: &ProgressSnapshot) -> Self {
        Self {
            round_number,
            observed_at_ms,
            sha256: snapshot.sha256.clone(),
            report: snapshot.document.clone(),
        }
    }

    /// The HTTP report this intent sends: the exact stored report under its stored stamp.
    pub fn report(&self) -> ProgressReportRequest {
        ProgressReportRequest {
            round_number: self.round_number,
            observed_at_ms: self.observed_at_ms,
            report: self.report.clone(),
        }
    }
}

/// One Result write the Worker has decided to send and not yet had acknowledged.
///
/// The intent stores the exact body (`text`, and the digest of that text) under the exact
/// `observedAtMs` so a replay after a crash, a lost acknowledgement, or a Worker restart
/// sends byte-identical content instead of inventing a newer stamp.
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
            sha256: text.as_deref().map(protocol::result_sha256),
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
    /// The Hub acknowledged this answer (stored, duplicate, or authoritatively declined).
    pub acked: bool,
}

/// One explicitly registered Artifact staged locally until the Hub confirms it.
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
    /// Immutable source Round captured when the local command was accepted; absent when no
    /// Round was provably open then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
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
    /// Immutable source Round captured when the local command was accepted; absent when no
    /// Round was provably open then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_round_number: Option<u32>,
    /// The Hub stored this Link.
    pub registered: bool,
    /// A removal was requested and still owes a Hub DELETE.
    pub remove_pending: bool,
}

/// Reports are numbered inside the same local write that records the observed facts.
/// A lost ACK leaves the exact report at the head for replay on the next connection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LifecycleQueue {
    next_seq: u64,
    pending: std::collections::VecDeque<LifecycleReport>,
    /// Historical lifecycle fact, not a control request. ACK removes the report but cannot
    /// undo the announced transition or allow a later Idle settlement.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) closing_announced: bool,
    /// A rejected startup is positive evidence of no turn, not a missing Begin.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) startup_rejected: bool,
}

impl Default for LifecycleQueue {
    fn default() -> Self {
        Self {
            next_seq: 1,
            pending: Default::default(),
            closing_announced: false,
            startup_rejected: false,
        }
    }
}

impl LifecycleQueue {
    pub fn enqueue(&mut self, event: LifecycleEvent, observed_at_ms: i64) {
        match event {
            LifecycleEvent::Closing => self.closing_announced = true,
            LifecycleEvent::Rejected { request_id: None } => self.startup_rejected = true,
            LifecycleEvent::Begin { .. } => self.startup_rejected = false,
            _ => {}
        }
        let seq = self.next_seq;
        self.next_seq = seq.checked_add(1).expect("lifecycle sequence exhausted");
        self.pending.push_back(LifecycleReport {
            seq,
            observed_at_ms,
            event,
        });
    }

    /// Put `event` immediately before an unsent trailing Finish, keeping `seq` contiguous.
    ///
    /// Returns whether Finish was the tail. Callers use this when handling ended before the
    /// open Round was settled.
    pub fn enqueue_before_trailing_finish(
        &mut self,
        event: LifecycleEvent,
        observed_at_ms: i64,
    ) -> bool {
        let Some(finish) = self.pending.back() else {
            return false;
        };
        if !matches!(finish.event, LifecycleEvent::Finish) {
            return false;
        }
        let finish = self.pending.pop_back().expect("finish was just observed");
        self.next_seq = finish.seq;
        self.enqueue(event, observed_at_ms);
        self.enqueue(LifecycleEvent::Finish, finish.observed_at_ms);
        true
    }

    pub fn head(&self) -> Option<&LifecycleReport> {
        self.pending.front()
    }

    /// An out-of-order receipt cannot consume a different report.
    pub fn acknowledge(&mut self, seq: u64) -> Option<LifecycleEvent> {
        if self.head()?.seq != seq {
            return None;
        }
        self.pending.pop_front().map(|report| report.event)
    }
}

/// One Task-local Round as the Worker observed it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalRound {
    /// Task-local, monotonic, starting at 1.
    pub number: u32,
    /// When the Worker observed the Round begin.
    pub started_at_ms: i64,
    /// When the Worker observed the Round settle.
    #[serde(default)]
    pub ended_at_ms: Option<i64>,
    /// Exact `events.jsonl` byte offset before the native record that opened the Round,
    /// recorded with the durable lifecycle observation. `None` when no boundary evidence was
    /// captured (for example a pre-provenance record); recovery never infers an offset.
    #[serde(default)]
    pub start_offset: Option<u64>,
    /// Exact `events.jsonl` byte offset after the native record that settled the Round,
    /// recorded independently of Activity uploads. `None` while open or when unknown.
    #[serde(default)]
    pub end_offset: Option<u64>,
    /// The idle input request ID that produced this Round, when known.
    #[serde(default)]
    pub request_id: Option<String>,
    /// Round-owned result text, when captured independently of Activity.
    #[serde(default)]
    pub result_text: Option<String>,
    /// Usage observed for this Round; unknown stays absent.
    #[serde(default)]
    pub usage: Option<protocol::Usage>,
    /// Observed completed tool-call duration in milliseconds, clamped to the Round
    /// duration; absent when tool telemetry was not observed.
    #[serde(default)]
    pub tool_duration_ms: Option<u64>,
    /// Completed tool-call count observed for this Round.
    #[serde(default)]
    pub tool_call_count: Option<u64>,
    /// Completed tool-call error count observed for this Round.
    #[serde(default)]
    pub tool_error_count: Option<u64>,
    /// Observation stamp of the latest pending or acknowledged tool-metric report.
    #[serde(default)]
    pub tool_observed_at_ms: Option<i64>,
    /// The result text has not been acknowledged by the Hub.
    #[serde(default)]
    pub result_pending: bool,
    /// The usage observation has not been acknowledged by the Hub.
    #[serde(default)]
    pub usage_pending: bool,
    /// The tool-call metrics have not been acknowledged by the Hub.
    #[serde(default)]
    pub tool_pending: bool,
}

impl LocalRound {
    /// A freshly opened Round with no observed end or output facts yet.
    pub fn new(number: u32, started_at_ms: i64) -> Self {
        Self {
            number,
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
        }
    }
}

/// One Round's Progress reconciliation state: the latest acknowledged digest, the durable
/// pending intent, and the observation high-water mark. Progress is Round-local, so a new
/// Round never inherits an earlier Round's stamp or digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RoundProgress {
    pub round_number: u32,
    /// SHA-256 of the Progress snapshot the Hub confirmed for this Round.
    #[serde(default)]
    pub acked_sha256: Option<String>,
    /// The observation stamp and digest persisted **before** sending.
    #[serde(default)]
    pub pending: Option<PendingProgress>,
    /// Highest `observedAtMs` already persisted for this Round's Progress.
    #[serde(default)]
    pub last_observed_ms: Option<i64>,
}

impl RoundProgress {
    pub fn new(round_number: u32) -> Self {
        Self {
            round_number,
            acked_sha256: None,
            pending: None,
            last_observed_ms: None,
        }
    }
}

/// One locally retained Task: durable correlation, pending report intent, and the last
/// content hashes and Activity offset reconciled with the Hub.
///
/// An archive attempt always transfers the whole object. Only confirmation is durable.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalTaskRecord {
    /// On-disk layout version; any other value (or a missing one) is rejected on load.
    pub version: u32,
    pub task_id: TaskId,
    pub slot_id: SlotId,
    pub executor_kind: ExecutorKind,
    /// Optional alias of the selected named `acp` Executor instance; absent for unnamed and
    /// non-ACP Executors. Durable so recovery and cancellation resolve the same adapter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executor_name: Option<String>,
    /// `worker/tasks/<taskId>/`; the Harness writes `result.md` here and per-Round files
    /// under `rounds/<number>/`.
    pub task_dir: PathBuf,
    /// Durable identity of the submitted Harness process group.
    pub execution_ref: Option<ExecutionRef>,
    /// Per-Task shim socket path when an interactive Harness runs through the shim.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shim_socket: Option<PathBuf>,
    /// PID of the thin shim process holding the interactive Harness stdin.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shim_pid: Option<u32>,
    /// `None` until local handling ends; then either owed (`Pending`) or accepted (`Acked`).
    pub finish: Option<FinishState>,
    /// The Worker itself observed the original process group disappear, so its Slot may be
    /// reused even before the Finish is acknowledged.
    pub group_observed_gone: bool,
    /// Ordered durable lifecycle queue (`storage.md`, `worker-protocol.md`).
    pub lifecycle: LifecycleQueue,
    /// SHA-256 of the Result text the Hub confirmed; `None` means "Hub holds no Result".
    pub result_acked_sha256: Option<String>,
    /// The exact Result body persisted **before** sending. It is cleared only in the same
    /// durable write that records the confirmed digest, so a crash in between replays it.
    pub result_pending: Option<PendingResult>,
    /// Highest `observedAtMs` already used for a Result report; the Hub rejects regressions.
    pub last_result_observed_ms: Option<i64>,
    /// Per-Round Progress reconciliation state, ordered by Round number.
    #[serde(default)]
    pub round_progress: Vec<RoundProgress>,
    /// Backend cancel answer (and optional reason) kept until acknowledged. An ACK with
    /// `recorded: false` is authoritative and retires it too, even though the Hub stored no
    /// answer because the Task was already terminal or the cancel was never requested.
    pub cancel: Option<CancelReport>,
    /// Task-local Rounds the Worker observed, ordered by number.
    #[serde(default)]
    pub rounds: Vec<LocalRound>,
    /// Whether the Hub verified and confirmed the exact Harness stdout archive. The local
    /// directory is retained until this becomes true.
    pub archive_confirmed: bool,
    /// Explicitly registered Artifacts still owed to the Hub.
    #[serde(default)]
    pub deliverable_artifacts: Vec<PendingArtifact>,
    /// Explicitly registered Links still owed to the Hub.
    #[serde(default)]
    pub deliverable_links: Vec<PendingLink>,
    /// The three scoped Prompt texts captured by the first committed claim.
    pub claim_context_snapshot: Option<ClaimContextSnapshot>,
    /// The `TaskDefinition` captured with the claim.
    pub task_definition: Option<TaskDefinition>,
    /// Why the local Adapter could not start the Harness, kept for diagnosis.
    pub submit_error: Option<String>,
    /// When this Task's local handling reached its terminal report.
    pub terminal_at_ms: Option<i64>,
    /// The Hub's authoritative archive stamp, persisted so cleanup survives a restart.
    #[serde(default)]
    pub archived_at_ms: Option<i64>,
    /// When the Worker spawned the Harness, observed locally at submit time.
    pub started_at_ms: Option<i64>,
    /// When the Worker observed local handling end.
    pub ended_at_ms: Option<i64>,
}

impl LocalTaskRecord {
    /// The Hub enters Closing implicitly on ordinary Auto completion (including
    /// a startup rejection). Remember that fact alongside the report, not as an
    /// extra Closing event. Manual Idle and interrupted Auto turns stay usable.
    pub fn enqueue_driver_event(&mut self, event: LifecycleEvent, observed_at_ms: i64) {
        if matches!(
            event,
            LifecycleEvent::Settle {
                reason: protocol::RoundEndReason::Idle,
                ..
            } | LifecycleEvent::Rejected { request_id: None }
        ) && self.task_definition.as_ref().is_some_and(|task| {
            task.execution.completion_policy == protocol::CompletionPolicy::Auto
        }) {
            self.lifecycle.closing_announced = true;
        }
        self.lifecycle.enqueue(event, observed_at_ms);
    }

    /// A freshly claimed Task with nothing executed or reported yet.
    pub fn new(
        task_id: TaskId,
        slot_id: SlotId,
        executor_kind: ExecutorKind,
        task_dir: PathBuf,
    ) -> Self {
        Self {
            version: RECORD_VERSION,
            task_id,
            slot_id,
            executor_kind,
            executor_name: None,
            task_dir,
            execution_ref: None,
            shim_socket: None,
            shim_pid: None,
            finish: None,
            group_observed_gone: false,
            lifecycle: LifecycleQueue::default(),
            result_acked_sha256: None,
            result_pending: None,
            last_result_observed_ms: None,
            round_progress: Vec::new(),
            cancel: None,
            rounds: Vec::new(),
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
        }
    }

    /// The configured Executor instance that owns this Task's adapter.
    pub fn executor_key(&self) -> crate::config::ExecutorKey {
        crate::config::ExecutorKey {
            kind: self.executor_kind,
            name: self.executor_name.clone(),
        }
    }

    /// Harness-authored Markdown Task Result file, appended or replaced across Rounds.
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

    /// The open Round, if the Worker observed one begin and no settle.
    pub fn open_round(&self) -> Option<&LocalRound> {
        self.rounds
            .iter()
            .rev()
            .find(|round| round.ended_at_ms.is_none())
    }

    /// `worker/tasks/<taskId>/rounds/<number>/progress.json` for one explicit Round.
    pub fn round_progress_path(&self, round_number: u32) -> PathBuf {
        TaskPaths::new(&self.task_dir).round_progress_path(round_number)
    }

    /// The Progress reconciliation state for `round_number`, creating it on first use.
    pub fn round_progress_mut(&mut self, round_number: u32) -> &mut RoundProgress {
        let index = match self
            .round_progress
            .iter()
            .position(|round| round.round_number == round_number)
        {
            Some(index) => index,
            None => {
                self.round_progress.push(RoundProgress::new(round_number));
                self.round_progress.len() - 1
            }
        };
        &mut self.round_progress[index]
    }

    /// The Progress reconciliation state for `round_number`, if one exists.
    pub fn round_progress(&self, round_number: u32) -> Option<&RoundProgress> {
        self.round_progress
            .iter()
            .find(|round| round.round_number == round_number)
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

    /// A pending Round Progress intent, if any.
    pub fn progress_pending(&self) -> Option<&PendingProgress> {
        self.round_progress
            .iter()
            .find_map(|round| round.pending.as_ref())
    }

    /// Whether this Task needs no further progress polling: its Finish is acknowledged, or
    /// a Finish report is already durable in the lifecycle queue.
    pub fn finish_acknowledged_or_owed(&self) -> bool {
        self.finish_acked() || self.lifecycle_is_finishing()
    }

    /// Whether handling has been concluded, so no further Round transition may be appended.
    ///
    /// A late telemetry observation may still extend the persisted Activity range, but it can
    /// never add a `Begin` or `Settle` after the durable `Finish` (or after the local end of
    /// handling that precedes it).
    pub fn lifecycle_concluded(&self) -> bool {
        self.finish_pending() || self.finish_acknowledged_or_owed()
    }

    /// Whether the lifecycle queue's newest report is Finish (handling has been concluded).
    pub fn lifecycle_is_finishing(&self) -> bool {
        matches!(
            self.lifecycle.pending.back().map(|pending| &pending.event),
            Some(LifecycleEvent::Finish)
        )
    }

    /// Whether nothing is still owed to the Hub: the Finish is acknowledged, the lifecycle
    /// queue is empty, and no Round fact, Result intent, Progress intent, Deliverable
    /// operation, or unacked cancel remains.
    ///
    /// A pending Round Result or Usage keeps the Task in the work set after Finish so its
    /// independent upload can still be retried; Finish never blocks on it, and it never
    /// blocks Finish.
    pub fn settled(&self) -> bool {
        self.finish_acked()
            && self.lifecycle.head().is_none()
            && self.result_pending.is_none()
            && self
                .rounds
                .iter()
                .all(|round| !round.result_pending && !round.usage_pending && !round.tool_pending)
            && self
                .round_progress
                .iter()
                .all(|round| round.pending.is_none())
            && self.cancel.as_ref().is_none_or(|cancel| cancel.acked)
            && self.deliverable_settled()
    }

    /// Whether every Deliverable operation is acknowledged and no staged copy remains owed.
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

    /// Whether the archive no longer blocks local pruning.
    pub fn archive_settled(&self) -> bool {
        !self.archive_required() || self.archive_confirmed
    }

    /// Whether the Hub's archive stamp is old enough to remove the local runtime directory.
    pub fn cleanup_due(&self, now_ms: i64) -> bool {
        self.archived_at_ms.is_some_and(|archived_at_ms| {
            now_ms >= archived_at_ms.saturating_add(TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS)
        })
    }

    /// Whether it is time to ask the Hub for this Task's archive stamp.
    pub fn archive_probe_due(&self, now_ms: i64) -> bool {
        self.archived_at_ms.is_none()
            && self.terminal_at_ms.is_none_or(|terminal_at_ms| {
                now_ms >= terminal_at_ms.saturating_add(TASK_ARCHIVE_AFTER_TERMINAL_MS)
            })
    }
}
