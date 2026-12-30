//! The Task record layout and its path/state accessors.

use std::path::PathBuf;

use protocol::{ClaimContextSnapshot, ExecutionRef, ExecutorKind, SlotId, TaskDefinition, TaskId};
use serde::{Deserialize, Serialize};

use super::{
    CancelReport, FinishState, LifecycleQueue, LocalRound, PendingArtifact, PendingLink,
    PendingResult, RoundProgress, RECORD_VERSION,
};
use crate::task_store::TaskPaths;
use protocol::{ControlAnswer, TaskControlPayload};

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
    /// Compact native-codec state captured at the most recent Round boundary. Legacy records
    /// omit it and take the byte-zero recovery scan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recovery_checkpoint: Option<crate::RecoveryCheckpoint>,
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
            recovery_checkpoint: None,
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

    /// Reserve an ID in the same atomic update that checks for a retry. Only a
    /// committed fresh reservation permits dispatch to the native driver.
    pub fn register_control(&mut self, request: &TaskControlPayload) -> Option<ControlAnswer> {
        let open_round = self.open_round().map(|round| round.number);
        let next_round = open_round.map_or_else(
            || {
                self.rounds
                    .last()
                    .map_or(1, |round| round.number.saturating_add(1))
            },
            |round| round.saturating_add(1),
        );
        self.lifecycle
            .recent
            .reserve(request, open_round, next_round)
    }

    pub fn record_control(&mut self, request_id: &str, answer: ControlAnswer) {
        self.lifecycle.recent.record(request_id, answer);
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
}
