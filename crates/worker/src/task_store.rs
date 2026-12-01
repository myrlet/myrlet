//! Worker per-Task local store: one `worker/tasks/<taskId>/task.json` record per Task,
//! loaded into an in-memory index at startup with write-through (`storage.md`,
//! `worker-protocol.md#worker-local-state-control-socket-and-shutdown`).
//!
//! `task.json` is Worker-private: it holds Task correlation, pending Finish/cancel/Result
//! intent, the last content hashes, the Activity `events.jsonl` read offset, and the last
//! uploaded Activity `seq`. The Harness owns `progress.json` and `result.md`; the Worker
//! never writes them. There is no separate state, progress, results, or inventory directory.

use crate::activity::tail::ActivityCheckpoint;
use crate::progress_watch::ProgressSnapshot;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{PoisonError, RwLock};

use myrlet_protocol::id::{ExecutionRef, SlotId, TaskId};
use myrlet_protocol::inventory::ExecutorKind;
use myrlet_protocol::paths::{
    ensure_private_dir, verify_private_dir, verify_private_file, write_private_file_atomic,
    PathError,
};
use myrlet_protocol::progress::{ProgressFileDocument, ProgressReportRequest};
use myrlet_protocol::task::CancelState;
use serde::{Deserialize, Serialize};

/// Name of the Worker-private record inside each Task directory.
const TASK_RECORD: &str = "task.json";

/// One Progress write the Worker has decided to send and not yet had acknowledged.
///
/// The intent stores the whole normalized report as its canonical wire bytes, so a replay
/// after a lost acknowledgement or a Worker restart sends exactly the same body under the
/// same `observedAtMs` without depending on the current `progress.json`. A newer valid
/// snapshot from the file supersedes it with a newer stamp.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PendingProgress {
    pub observed_at_ms: i64,
    /// Lowercase hex SHA-256 of `canonical`.
    pub sha256: String,
    /// Canonical known-field JSON encoding of the normalized report.
    pub canonical: Vec<u8>,
}

impl PendingProgress {
    /// Build the durable intent for one validated snapshot at a fixed stamp.
    pub fn new(observed_at_ms: i64, snapshot: &ProgressSnapshot) -> Self {
        Self {
            observed_at_ms,
            sha256: snapshot.sha256.clone(),
            canonical: snapshot.canonical.clone(),
        }
    }

    /// The HTTP report this intent sends: the exact stored body under its stored stamp.
    pub fn report(&self) -> Option<ProgressReportRequest> {
        let report: ProgressFileDocument = serde_json::from_slice(&self.canonical).ok()?;
        Some(ProgressReportRequest {
            observed_at_ms: self.observed_at_ms,
            report,
        })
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

/// One locally retained Task: durable correlation, pending report intent, and the last
/// content hashes and Activity offset reconciled with the Hub.
///
/// The Worker is the Task's single Progress, Result, and Activity writer, so the record
/// keeps only "what the Hub last confirmed", never a revision or a history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LocalTaskRecord {
    pub task_id: TaskId,
    pub slot_id: SlotId,
    pub executor_kind: ExecutorKind,
    /// `worker/tasks/<taskId>/`; the Harness writes `progress.json` and `result.md` here.
    pub task_dir: PathBuf,
    /// Durable identity of the submitted Harness process group.
    #[serde(default)]
    pub execution_ref: Option<ExecutionRef>,
    /// End of handling observed locally; the Finish report is still outstanding.
    pub finish_pending: bool,
    /// The Hub accepted the Finish.
    pub finish_acked: bool,
    /// The Worker itself observed the original process group disappear, so its Slot may be
    /// reused even before the Finish is acknowledged.
    #[serde(default)]
    pub group_observed_gone: bool,
    /// SHA-256 of the Result text the Hub confirmed; `None` means "Hub holds no Result".
    #[serde(default)]
    pub result_acked_sha256: Option<String>,
    /// The exact Result body persisted **before** sending. It is cleared only in the same
    /// durable write that records the confirmed digest, so a crash in between replays it.
    #[serde(default)]
    pub result_pending: Option<PendingResult>,
    /// SHA-256 of the Progress snapshot the Hub confirmed.
    #[serde(default)]
    pub progress_acked_sha256: Option<String>,
    /// The observation stamp and digest persisted **before** sending, so a lost
    /// acknowledgement replays byte-identically. Advanced only on a newer snapshot.
    #[serde(default)]
    pub progress_pending: Option<PendingProgress>,
    /// Highest `observedAtMs` already persisted for a Progress write.
    #[serde(default)]
    pub last_progress_observed_ms: Option<i64>,
    /// Highest `observedAtMs` already used for a Result report; the Hub rejects regressions.
    #[serde(default)]
    pub last_result_observed_ms: Option<i64>,
    /// Backend cancel answer (and optional reason) kept until acknowledged.
    #[serde(default)]
    pub cancel_report: Option<(CancelState, Option<String>)>,
    pub cancel_acked: bool,
    /// Durable Activity progress: accepted byte offset, next free `seq`, unresolved tool
    /// calls, and run facts. Persisted after every accepted upload so a restart resumes
    /// without reusing a `seq` or losing a pending tool completion.
    #[serde(default = "crate::activity::tail::ActivityCheckpoint::fresh")]
    pub activity: ActivityCheckpoint,
    /// The exact startup prompt passed to the Harness, so Activity `seq 0` survives a
    /// restart and remains byte-identical.
    #[serde(default)]
    pub startup_prompt: String,
    /// Why the local Adapter could not start the Harness, kept for diagnosis. The Task is
    /// still converged through the ordinary Finish report; this is an observation, never a
    /// success/failure verdict.
    #[serde(default)]
    pub submit_error: Option<String>,
    /// When this Task's local handling reached its terminal report, for retention pruning.
    #[serde(default)]
    pub terminal_at_ms: Option<i64>,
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
            finish_pending: false,
            finish_acked: false,
            group_observed_gone: false,
            result_acked_sha256: None,
            result_pending: None,
            progress_acked_sha256: None,
            progress_pending: None,
            last_progress_observed_ms: None,
            last_result_observed_ms: None,
            cancel_report: None,
            cancel_acked: false,
            activity: ActivityCheckpoint::fresh(),
            startup_prompt: String::new(),
            submit_error: None,
            terminal_at_ms: None,
        }
    }

    /// Harness-authored Progress file.
    pub fn progress_path(&self) -> PathBuf {
        self.task_dir.join("progress.json")
    }

    /// Harness-authored Markdown Result file.
    pub fn result_path(&self) -> PathBuf {
        self.task_dir.join("result.md")
    }

    /// Captured Harness stdout.
    pub fn events_path(&self) -> PathBuf {
        self.task_dir.join("events.jsonl")
    }

    /// Whether the Task's Slot is still occupied. A Slot frees only once the Finish is
    /// acknowledged or the Worker observed the original process group gone.
    pub fn occupies_slot(&self) -> bool {
        !self.finish_acked && !self.group_observed_gone
    }

    /// Whether nothing is still owed to the Hub for this Task: the Finish is acknowledged
    /// and no Progress intent, Result intent, or unacked cancel remains. Only a settled Task
    /// may be pruned, so a running, recovering, or still-reporting Task directory is never
    /// removed.
    pub fn settled(&self) -> bool {
        self.finish_acked
            && self.progress_pending.is_none()
            && self.result_pending.is_none()
            && self
                .cancel_report
                .as_ref()
                .is_none_or(|_| self.cancel_acked)
    }
}

/// Per-Task store rooted at `worker/tasks/`: an in-memory index loaded once at startup,
/// with write-through on every change. Slot selection, report flushes, and cancels read
/// this index, never a disk rescan.
#[derive(Debug)]
pub struct TaskStore {
    tasks_dir: PathBuf,
    index: RwLock<BTreeMap<TaskId, LocalTaskRecord>>,
}

impl TaskStore {
    /// Verify `worker/tasks/` is private and load every existing Task record into memory.
    /// Corrupt or unsafe records fail closed instead of being silently dropped.
    pub fn open(tasks_dir: PathBuf) -> Result<Self, StoreError> {
        ensure_private_dir(&tasks_dir)?;
        let mut index = BTreeMap::new();
        for entry in std::fs::read_dir(&tasks_dir).map_err(|source| StoreError::Io {
            path: tasks_dir.clone(),
            source,
        })? {
            let dir = entry
                .map_err(|source| StoreError::Io {
                    path: tasks_dir.clone(),
                    source,
                })?
                .path();
            if let Some(record) = load_record(&tasks_dir, &dir)? {
                index.insert(record.task_id.clone(), record);
            }
        }
        Ok(Self {
            tasks_dir,
            index: RwLock::new(index),
        })
    }

    /// Every retained record, ordered by `taskId`.
    pub fn load_all(&self) -> Vec<LocalTaskRecord> {
        self.read().values().cloned().collect()
    }

    /// One retained Task, or `None` when this Worker never registered it.
    pub fn get(&self, task_id: &TaskId) -> Option<LocalTaskRecord> {
        self.read().get(task_id).cloned()
    }

    /// Durably register a claimed Task **before** invoking the Harness. Returns `false`
    /// when the `taskId` is already registered, so a replayed claim reply can never launch
    /// a second execution.
    pub fn register_if_absent(&self, record: LocalTaskRecord) -> Result<bool, StoreError> {
        let mut index = self.write_guard();
        if index.contains_key(&record.task_id) {
            return Ok(false);
        }
        self.write(&record)?;
        index.insert(record.task_id.clone(), record);
        Ok(true)
    }

    /// Read-modify-write one record **disk-first**: the mutated copy is persisted before it
    /// replaces the in-memory value, so memory never claims durable state that was not
    /// written. Returns `Ok(None)` when the Task is not registered, and an error (with the
    /// previous in-memory value intact) when the write fails.
    ///
    /// Callers that coordinate a Hub write with local state must treat `Err` as "nothing
    /// changed" and never send on the strength of an unpersisted intent.
    pub fn update(
        &self,
        task_id: &TaskId,
        mutate: impl FnOnce(&mut LocalTaskRecord),
    ) -> Result<Option<LocalTaskRecord>, StoreError> {
        let mut index = self.write_guard();
        let Some(record) = index.get(task_id) else {
            return Ok(None);
        };
        let mut next = record.clone();
        mutate(&mut next);
        if &next == record {
            // A no-op poll never rewrites `task.json`.
            return Ok(Some(next));
        }
        self.write(&next)?;
        index.insert(task_id.clone(), next.clone());
        Ok(Some(next))
    }

    /// Slots still occupied by local handling.
    pub fn occupied_slots(&self) -> Vec<SlotId> {
        self.read()
            .values()
            .filter(|record| record.occupies_slot())
            .map(|record| record.slot_id.clone())
            .collect()
    }

    /// Task IDs still bound to this Worker (no acknowledged Finish), for `worker.hello`.
    pub fn retained_task_ids(&self) -> Vec<TaskId> {
        self.read()
            .values()
            .filter(|record| !record.finish_acked)
            .map(|record| record.task_id.clone())
            .collect()
    }

    /// Forget one fully settled Task: remove its in-memory record and its per-Task
    /// directory. The caller must have proven the Task is terminal and that nothing is
    /// still pending (Finish acknowledged, no outstanding Progress/Result/Activity intent).
    /// Missing files are not an error; the record is dropped last so a failure leaves a
    /// retryable state.
    pub fn prune(&self, task_id: &TaskId) -> Result<bool, StoreError> {
        if !task_id.is_valid_segment() {
            return Err(StoreError::InvalidTaskId(task_id.to_string()));
        }
        // Serialize the filesystem removal with every register/update. A concurrent `update`
        // must either finish before the directory disappears or observe the removed index.
        let mut index = self.write_guard();
        let dir = self.tasks_dir.join(task_id.as_str());
        // Re-verify the exact canonical entry immediately before removal: a symlinked,
        // non-directory, or over-permissive path is never traversed or `remove_dir_all`-ed.
        match std::fs::symlink_metadata(&dir) {
            Ok(metadata) if metadata.file_type().is_symlink() => {
                return Err(StoreError::UnsafeTaskDir {
                    path: dir,
                    reason: "refusing to prune a symlinked Task directory".to_string(),
                });
            }
            Ok(metadata) if !metadata.is_dir() => {
                return Err(StoreError::UnsafeTaskDir {
                    path: dir,
                    reason: "refusing to prune a non-directory Task entry".to_string(),
                });
            }
            Ok(_) => verify_private_dir(&dir).map_err(|error| StoreError::UnsafeTaskDir {
                path: dir.clone(),
                reason: error.to_string(),
            })?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(StoreError::Io { path: dir, source }),
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(StoreError::Io { path: dir, source }),
        }
        Ok(index.remove(task_id).is_some())
    }

    /// Whether nothing is still owed to the Hub for this Task: the Finish is acknowledged
    /// and no Progress intent, reconciliation debt, Result revision, or unacked cancel
    /// remains. Activity convergence is tracked in memory by the runtime, not here.
    pub fn settled(&self, task_id: &TaskId) -> bool {
        self.read()
            .get(task_id)
            .is_some_and(LocalTaskRecord::settled)
    }

    /// The private directory for one Task, verified `0700` and created if absent.
    pub fn task_dir(&self, task_id: &TaskId) -> Result<PathBuf, StoreError> {
        if !task_id.is_valid_segment() {
            return Err(StoreError::InvalidTaskId(task_id.to_string()));
        }
        let dir = self.tasks_dir.join(task_id.as_str());
        ensure_private_dir(&dir)?;
        Ok(dir)
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, BTreeMap<TaskId, LocalTaskRecord>> {
        self.index.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_guard(&self) -> std::sync::RwLockWriteGuard<'_, BTreeMap<TaskId, LocalTaskRecord>> {
        self.index.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Persist one record atomically under its Task directory (`0600` file, `0700` dir).
    fn write(&self, record: &LocalTaskRecord) -> Result<(), StoreError> {
        // A record may never carry a `taskDir` that differs from its canonical private
        // directory; a recovered record is re-validated before it can be written back.
        let expected = canonical_task_dir(&self.tasks_dir, &record.task_id)?;
        if record.task_dir != expected {
            return Err(StoreError::TaskDirMismatch {
                task_id: record.task_id.clone(),
                found: record.task_dir.clone(),
                expected,
            });
        }
        // Re-verify the exact directory entry before writing, so a swapped symlink or a
        // widened mode fails closed rather than receiving a write.
        verify_private_dir(&record.task_dir)?;
        let path = record.task_dir.join(TASK_RECORD);
        let bytes = serde_json::to_vec(record).map_err(|source| StoreError::Record {
            path: path.clone(),
            source,
        })?;
        write_private_file_atomic(&path, &bytes)?;
        Ok(())
    }
}

/// Failures of the local per-Task store.
#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("task id {0:?} is not a safe single path segment")]
    InvalidTaskId(String),
    #[error("task record at {path:?} is not a valid record document")]
    Record {
        path: PathBuf,
        #[source]
        source: serde_json::Error,
    },
    #[error("task store I/O error at {path:?}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    /// An entry under `worker/tasks/` is not a safe private Task directory. Recovery fails
    /// closed instead of adopting, `chmod`-ing, or skipping it.
    #[error("unsafe Task directory {path:?}: {reason}")]
    UnsafeTaskDir { path: PathBuf, reason: String },
    /// A recovered record's `taskDir` is not the canonical private directory for its ID
    /// (traversal, symlink, relative, or external path) or disagrees with its directory name.
    #[error("task record for {task_id:?} names taskDir {found:?}, expected {expected:?}")]
    TaskDirMismatch {
        task_id: TaskId,
        found: PathBuf,
        expected: PathBuf,
    },
    #[error(transparent)]
    Path(#[from] PathError),
}

/// Load and fully validate one `worker/tasks/<taskId>/` entry.
///
/// Returns `Ok(None)` only for the one defined recovery case: a canonical, private Task
/// directory that has no `task.json` yet (the Worker created the directory but crashed
/// before the first durable write). Every unsafe or corrupt entry fails closed.
///
/// (`storage.md#worker-per-task-directory-and-taskjson`): the directory is created `0700`
/// before launch and `task.json` is written on registration; an empty canonical directory
/// is therefore a legitimate recovery state, never a reason to traverse anything else.
fn load_record(tasks_dir: &Path, dir: &Path) -> Result<Option<LocalTaskRecord>, StoreError> {
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return Err(StoreError::UnsafeTaskDir {
            path: dir.to_path_buf(),
            reason: "Task entry name is not valid UTF-8".to_string(),
        });
    };
    // The directory name must be a valid Task ID segment, and the entry must never resolve
    // through a symlink nor be anything but an owner-only directory.
    if !TaskId::new(name).is_valid_segment() {
        return Err(StoreError::InvalidTaskId(name.to_string()));
    }
    verify_private_dir(dir).map_err(|error| StoreError::UnsafeTaskDir {
        path: dir.to_path_buf(),
        reason: error.to_string(),
    })?;
    let task_id = TaskId::new(name);
    let expected = canonical_task_dir(tasks_dir, &task_id)?;
    if dir != expected {
        return Err(StoreError::TaskDirMismatch {
            task_id,
            found: dir.to_path_buf(),
            expected,
        });
    }
    let record_path = dir.join(TASK_RECORD);
    verify_private_file(&record_path)?;
    let bytes = match std::fs::read(&record_path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(StoreError::Io {
                path: record_path,
                source,
            })
        }
    };
    let record: LocalTaskRecord =
        serde_json::from_slice(&bytes).map_err(|source| StoreError::Record {
            path: record_path,
            source,
        })?;
    // The stored identity and `taskDir` must agree with the directory name and the
    // canonical private path derived from `tasks_dir`; any mismatch fails closed.
    if record.task_id != task_id {
        return Err(StoreError::TaskDirMismatch {
            task_id,
            found: record.task_dir.clone(),
            expected,
        });
    }
    if record.task_dir != expected {
        return Err(StoreError::TaskDirMismatch {
            task_id,
            found: record.task_dir,
            expected,
        });
    }
    Ok(Some(record))
}

/// The canonical private Task directory `tasks_dir/<taskId>`; the ID must be one safe
/// segment, so the result never escapes the Task root.
fn canonical_task_dir(tasks_dir: &Path, task_id: &TaskId) -> Result<PathBuf, StoreError> {
    if !task_id.is_valid_segment() {
        return Err(StoreError::InvalidTaskId(task_id.to_string()));
    }
    Ok(tasks_dir.join(task_id.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::sync::Arc;
    use std::time::Duration;

    fn store(temp: &tempfile::TempDir) -> (TaskStore, TaskId, PathBuf) {
        ensure_private_dir(&temp.path().join("worker")).unwrap();
        let tasks = temp.path().join("worker/tasks");
        ensure_private_dir(&tasks).unwrap();
        let task_id = TaskId::new("task_prune_race");
        let dir = tasks.join(task_id.as_str());
        ensure_private_dir(&dir).unwrap();
        let record = LocalTaskRecord::new(
            task_id.clone(),
            SlotId::new("slot-1"),
            ExecutorKind::Process,
            dir.clone(),
        );
        let store = TaskStore::open(tasks).unwrap();
        store.register_if_absent(record).unwrap();
        (store, task_id, dir)
    }

    #[test]
    fn prune_waits_for_an_in_flight_update_to_finish_before_removing() {
        let temp = tempfile::tempdir().unwrap();
        let (store, task_id, dir) = store(&temp);
        let store = Arc::new(store);

        let (update_started_tx, update_started_rx) = mpsc::channel();
        let (release_update_tx, release_update_rx) = mpsc::channel();
        let updater = {
            let store = Arc::clone(&store);
            let task_id = task_id.clone();
            std::thread::spawn(move || {
                store
                    .update(&task_id, move |record| {
                        update_started_tx.send(()).unwrap();
                        release_update_rx.recv().unwrap();
                        record.submit_error = Some("serialized update".to_owned());
                    })
                    .unwrap()
            })
        };
        update_started_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("update acquired the store write lock");

        let (pruned_tx, pruned_rx) = mpsc::channel();
        let pruner = {
            let store = Arc::clone(&store);
            let task_id = task_id.clone();
            std::thread::spawn(move || {
                let result = store.prune(&task_id).unwrap();
                pruned_tx.send(result).unwrap();
            })
        };

        assert!(
            pruned_rx.recv_timeout(Duration::from_millis(100)).is_err(),
            "prune must wait for the in-flight update rather than remove underneath it"
        );
        release_update_tx.send(()).unwrap();
        updater.join().unwrap().expect("updated record");
        assert!(pruned_rx.recv_timeout(Duration::from_secs(2)).unwrap());
        pruner.join().unwrap();
        assert!(!dir.exists());
        assert!(store.get(&task_id).is_none());
    }
}
