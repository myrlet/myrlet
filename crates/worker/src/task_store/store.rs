//! The in-memory Task index and its write-through operations.

use super::filesystem::{canonical_task_dir, load_record, verify_staging_paths, TASK_RECORD};
use super::LocalTaskRecord;
use protocol::{ensure_private_dir, verify_private_dir, write_private_file_atomic, PathError};
use protocol::{ExecutionRef, SlotId, TaskId};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, RwLock};

/// Both indexes change only after the durable write succeeds.
#[derive(Debug, Default)]
struct Index {
    records: BTreeMap<TaskId, LocalTaskRecord>,
    work: BTreeSet<TaskId>,
    archives: BTreeSet<TaskId>,
}
impl Index {
    fn insert(&mut self, record: LocalTaskRecord) {
        if record.settled() {
            self.work.remove(&record.task_id);
        } else {
            self.work.insert(record.task_id.clone());
        }
        if record.finish_acked() && !record.archive_settled() {
            self.archives.insert(record.task_id.clone());
        } else {
            self.archives.remove(&record.task_id);
        }
        self.records.insert(record.task_id.clone(), record);
    }
}

/// Retention facts the periodic maintenance tick checks for one Task.
///
/// Cloning this projection copies a few scalar fields; it never copies the prompt snapshot,
/// Task definition, or pending payloads carried by a full [`LocalTaskRecord`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskMaintenanceView {
    pub task_id: TaskId,
    /// Nothing is still owed to the Hub.
    pub settled: bool,
    /// The archive no longer blocks local pruning.
    pub archive_settled: bool,
    /// The Hub archive stamp is old enough to remove the local directory.
    pub cleanup_due: bool,
    /// It is time to ask the Hub for this Task's archive stamp.
    pub archive_probe_due: bool,
}

/// Per-Task store rooted at `worker/tasks/`: an in-memory index loaded once at startup,
/// with write-through on every change. Slot selection, report flushes, and cancels read
/// this index, never a disk rescan.
#[derive(Debug)]
pub struct TaskStore {
    tasks_dir: PathBuf,
    /// Serializes disk-writing operations (`register_if_absent`, `update`, `prune`) with
    /// each other while leaving the index readable during serialization and fsync.
    writes: Mutex<()>,
    index: RwLock<Index>,
}

impl TaskStore {
    /// Verify `worker/tasks/` is private and load every existing Task record into memory.
    /// Corrupt or unsafe records fail closed instead of being silently dropped.
    pub fn open(tasks_dir: PathBuf) -> Result<Self, StoreError> {
        ensure_private_dir(&tasks_dir)?;
        let mut index = Index::default();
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
                index.insert(record);
            }
        }
        Ok(Self {
            tasks_dir,
            writes: Mutex::new(()),
            index: RwLock::new(index),
        })
    }

    /// Every retained record, ordered by `taskId`. Callers that only need identity or a
    /// count must use [`Self::task_ids`] or [`Self::len`] instead of cloning full records.
    pub fn load_all(&self) -> Vec<LocalTaskRecord> {
        self.read().records.values().cloned().collect()
    }

    /// Retention projections for every retained Task, ordered by `taskId`, for the periodic
    /// maintenance tick. Only the small scalar retention facts are copied; no record payload
    /// leaves the index.
    pub fn maintenance_views(&self, now_ms: i64) -> Vec<TaskMaintenanceView> {
        let index = self.read();
        index
            .records
            .values()
            .map(|record| TaskMaintenanceView {
                task_id: record.task_id.clone(),
                settled: record.settled(),
                archive_settled: record.archive_settled(),
                cleanup_due: record.cleanup_due(now_ms),
                archive_probe_due: record.archive_probe_due(now_ms),
            })
            .collect()
    }

    /// Every retained Task ID, ordered by `taskId`.
    pub fn task_ids(&self) -> Vec<TaskId> {
        self.read().records.keys().cloned().collect()
    }

    /// Live or unsettled Tasks only. A new explicit local intent re-enters this set.
    pub fn work_ids(&self) -> Vec<TaskId> {
        self.read().work.iter().cloned().collect()
    }

    /// Archive delivery has its own slow pass. A confirmed directory is retained
    /// for cleanup but no longer causes file discovery or HTTP polling.
    pub fn archive_ids(&self) -> Vec<TaskId> {
        self.read().archives.iter().cloned().collect()
    }

    /// The next unacknowledged cancellation in round-robin order.
    pub fn pending_cancel(&self, after: Option<&TaskId>) -> Option<(TaskId, super::CancelReport)> {
        use std::ops::Bound::{Excluded, Unbounded};
        let index = self.read();
        let start = after.map_or(Unbounded, Excluded);
        index
            .work
            .range((start, Unbounded))
            .chain(index.work.iter().take_while(|id| Some(*id) <= after))
            .find_map(|id| {
                let cancel = index.records.get(id)?.cancel.as_ref()?;
                (!cancel.acked).then(|| (id.clone(), cancel.clone()))
            })
    }

    /// Number of retained Task records.
    pub fn len(&self) -> usize {
        self.read().records.len()
    }

    /// Whether the store retains no Task records.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The recorded process group for one Task that still needs a disappearance probe.
    pub fn pending_group_probe(&self, task_id: &TaskId) -> Option<ExecutionRef> {
        let index = self.read();
        let record = index.records.get(task_id)?;
        (!record.group_observed_gone)
            .then(|| record.execution_ref.clone())
            .flatten()
    }

    /// One retained Task, or `None` when this Worker never registered it.
    pub fn get(&self, task_id: &TaskId) -> Option<LocalTaskRecord> {
        self.read().records.get(task_id).cloned()
    }

    /// Durably register a claimed Task **before** invoking the Harness. Returns `false`
    /// when the `taskId` is already registered, so a replayed claim reply can never launch
    /// a second execution.
    pub fn register_if_absent(&self, record: LocalTaskRecord) -> Result<bool, StoreError> {
        let _serial = self.write_serial();
        if self.read().records.contains_key(&record.task_id) {
            return Ok(false);
        }
        self.write(&record)?;
        self.write_guard().insert(record);
        Ok(true)
    }

    /// Read-modify-write one record **disk-first**: the mutated copy is persisted before it
    /// replaces the in-memory value, so memory never claims durable state that was not
    /// written. Returns `Ok(None)` when the Task is not registered, and an error (with the
    /// previous in-memory value intact) when the write fails.
    ///
    /// Writers serialize on the store's write guard, but the index stays readable while the
    /// record is cloned, mutated, serialized, and fsynced; the write lock is taken only to
    /// swap the persisted value into the index.
    ///
    /// Callers that coordinate a Hub write with local state must treat `Err` as "nothing
    /// changed" and never send on the strength of an unpersisted intent.
    pub fn update(
        &self,
        task_id: &TaskId,
        mutate: impl FnOnce(&mut LocalTaskRecord),
    ) -> Result<Option<LocalTaskRecord>, StoreError> {
        let _serial = self.write_serial();
        let Some(record) = self.get(task_id) else {
            return Ok(None);
        };
        let mut next = record.clone();
        mutate(&mut next);
        if next == record {
            // A no-op poll never rewrites `task.json`.
            return Ok(Some(next));
        }
        if let Some(round) = next.open_round().filter(|_| record.open_round().is_none()) {
            verify_private_dir(&next.task_dir)?;
            let paths = super::TaskPaths::new(&next.task_dir);
            ensure_private_dir(&paths.rounds_dir())?;
            ensure_private_dir(&paths.round_dir(round.number))?;
        }
        self.write(&next)?;
        self.write_guard().insert(next.clone());
        Ok(Some(next))
    }

    /// Slots still occupied by local handling.
    pub fn occupied_slots(&self) -> Vec<SlotId> {
        let index = self.read();
        index
            .work
            .iter()
            .filter_map(|id| index.records.get(id))
            .filter(|record| record.occupies_slot())
            .map(|record| record.slot_id.clone())
            .collect()
    }

    /// Task IDs still bound to this Worker (no acknowledged Finish), for `worker.hello`.
    pub fn retained_task_ids(&self) -> Vec<TaskId> {
        let index = self.read();
        index
            .work
            .iter()
            .filter_map(|id| index.records.get(id))
            .filter(|record| !record.finish_acked())
            .map(|record| record.task_id.clone())
            .collect()
    }

    /// Forget one fully settled Task: remove its in-memory record and its per-Task
    /// directory. The caller must have proven the Task is terminal and that nothing is
    /// still pending (Finish acknowledged, no outstanding Progress/Result/Activity intent).
    /// A non-empty `artifacts/` staging directory defers the removal and keeps the record.
    /// Missing files are not an error; the record is dropped last so a failure leaves a
    /// retryable state.
    pub fn prune(&self, task_id: &TaskId) -> Result<bool, StoreError> {
        // Serialize the filesystem removal with every register/update. A concurrent `update`
        // must either finish before the directory disappears or observe the removed index.
        // Only this canonical runtime directory is removed; confirmed Deliverables/Artifacts
        // are Hub-owned, and the local `artifacts/` staging area is already proven empty.
        let _serial = self.write_serial();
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
        // Staged Artifact bytes live under `<task_dir>/artifacts/` until the Hub confirms
        // them. Removing the directory would discard a pending upload, so defer cleanup
        // (without dropping the record) while any staged entry remains.
        if !artifact_staging_is_empty(&dir)? {
            return Ok(false);
        }
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(source) => return Err(StoreError::Io { path: dir, source }),
        }
        let mut index = self.write_guard();
        index.work.remove(task_id);
        index.archives.remove(task_id);
        Ok(index.records.remove(task_id).is_some())
    }

    /// Reconcile local Artifact staging after a restart.
    ///
    /// A confirmed Artifact's staged copy is released; it is no longer owed. Every other
    /// staging entry is left in place: an unreferenced file or a pending intent whose copy
    /// is missing is handled conservatively, and a non-empty `artifacts/` directory defers
    /// Task-directory cleanup. The Hub sync decides whether a pending intent is confirmed.
    pub fn reconcile_deliverables(&self) -> Result<(), StoreError> {
        for record in self.load_all() {
            let dir = super::TaskPaths::new(&record.task_dir).artifacts_dir();
            match std::fs::symlink_metadata(&dir) {
                Ok(metadata) if metadata.file_type().is_symlink() => {
                    return Err(StoreError::UnsafeTaskDir {
                        path: dir,
                        reason: "refusing to use a symlinked Artifact staging directory"
                            .to_string(),
                    });
                }
                Ok(metadata) if !metadata.is_dir() => {
                    return Err(StoreError::UnsafeTaskDir {
                        path: dir,
                        reason: "Artifact staging entry is not a directory".to_string(),
                    });
                }
                Ok(_) => verify_private_dir(&dir)?,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(source) => return Err(StoreError::Io { path: dir, source }),
            }

            // Check every referenced entry before removing anything in this directory.
            // A missing copy is still reconciled with the Hub, never treated as confirmed.
            for artifact in &record.deliverable_artifacts {
                protocol::verify_private_file(&artifact.staged_path)?;
            }

            // A completed task.json write is the sole publication boundary. Only
            // exclusively created staging names can be reaped after interruption.
            for item in std::fs::read_dir(&dir)
                .map_err(|source| StoreError::Io {
                    path: dir.clone(),
                    source,
                })?
                .flatten()
            {
                let name = item.file_name();
                let owned = name
                    .to_str()
                    .and_then(|s| s.strip_prefix(".staging-art_"))
                    .is_some_and(|s| {
                        s.len() == 32
                            && s.bytes()
                                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                    });
                if owned
                    && !record
                        .deliverable_artifacts
                        .iter()
                        .any(|a| a.staged_path == item.path())
                    && protocol::verify_private_file(&item.path()).is_ok()
                {
                    let _ = std::fs::remove_file(item.path());
                }
            }
            for artifact in &record.deliverable_artifacts {
                if artifact.confirmed {
                    // The Hub already holds verified bytes; the staged copy is releasable.
                    let _ = std::fs::remove_file(&artifact.staged_path);
                }
            }
        }
        Ok(())
    }

    /// The private directory for one Task, verified `0700` and created if absent.
    pub fn task_dir(&self, task_id: &TaskId) -> Result<PathBuf, StoreError> {
        let dir = self.tasks_dir.join(task_id.as_str());
        ensure_private_dir(&dir)?;
        Ok(dir)
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Index> {
        self.index.read().unwrap_or_else(PoisonError::into_inner)
    }

    fn write_guard(&self) -> std::sync::RwLockWriteGuard<'_, Index> {
        self.index.write().unwrap_or_else(PoisonError::into_inner)
    }

    /// Hold the store's single-writer serialization without locking the index.
    fn write_serial(&self) -> std::sync::MutexGuard<'_, ()> {
        self.writes.lock().unwrap_or_else(PoisonError::into_inner)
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
        verify_staging_paths(record)?;
        let path = record.task_dir.join(TASK_RECORD);
        let bytes = serde_json::to_vec(record).map_err(|source| StoreError::Record {
            path: path.clone(),
            source,
        })?;
        write_private_file_atomic(&path, &bytes)?;
        Ok(())
    }
}

/// Whether the Task's Artifact staging directory is absent or empty.
///
/// Staged bytes stay under the Task directory until the Hub confirms them, so a non-empty
/// staging directory means a pending upload and cleanup must be deferred. The staging entry
/// is validated like any other private directory: a symlink, a non-directory, or a widened
/// mode fails closed instead of being traversed.
fn artifact_staging_is_empty(task_dir: &Path) -> Result<bool, StoreError> {
    let staging = task_dir.join("artifacts");
    match std::fs::symlink_metadata(&staging) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(StoreError::UnsafeTaskDir {
            path: staging,
            reason: "refusing to traverse a symlinked Artifact staging directory".to_string(),
        }),
        Ok(metadata) if !metadata.is_dir() => Err(StoreError::UnsafeTaskDir {
            path: staging,
            reason: "Artifact staging path is not a directory".to_string(),
        }),
        Ok(_) => {
            verify_private_dir(&staging).map_err(|error| StoreError::UnsafeTaskDir {
                path: staging.clone(),
                reason: error.to_string(),
            })?;
            let mut entries = std::fs::read_dir(&staging).map_err(|source| StoreError::Io {
                path: staging.clone(),
                source,
            })?;
            match entries.next() {
                None => Ok(true),
                Some(Ok(_)) => Ok(false),
                Some(Err(source)) => Err(StoreError::Io {
                    path: staging,
                    source,
                }),
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(true),
        Err(source) => Err(StoreError::Io {
            path: staging,
            source,
        }),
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
    /// A record written by a different on-disk layout is rejected instead of adopted.
    #[error("task record at {path:?} has version {found}, expected {expected}")]
    UnsupportedRecordVersion {
        path: PathBuf,
        found: u32,
        expected: u32,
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_store::LocalTaskRecord;
    use protocol::{ClaimContextSnapshot, ExecutorKind, SpaceId, WorkerId};
    use std::sync::mpsc;
    use std::time::Duration;

    fn store_with_record(task_id: &str) -> (tempfile::TempDir, TaskStore, TaskId) {
        let temp = tempfile::tempdir().unwrap();
        ensure_private_dir(&temp.path().join("worker")).unwrap();
        let tasks = temp.path().join("worker/tasks");
        ensure_private_dir(&tasks).unwrap();
        let task_id = TaskId::new(task_id).unwrap();
        let dir = tasks.join(task_id.as_str());
        ensure_private_dir(&dir).unwrap();
        let store = TaskStore::open(tasks).unwrap();
        store
            .register_if_absent(LocalTaskRecord::new(
                task_id.clone(),
                SlotId::new("slot-1"),
                ExecutorKind::Process,
                dir,
            ))
            .unwrap();
        (temp, store, task_id)
    }

    /// Readers of the index are never blocked by an in-flight update: the write lock is held
    /// only to swap the persisted record in, not across the mutation closure, serialization,
    /// or the atomic fsync. A mutation that pauses mid-way must not block a concurrent `get`
    /// or `len`, and the on-disk record is the same canonical `task.json` format.
    #[test]
    fn update_does_not_hold_the_index_lock_across_the_mutation_and_fsync() {
        let (_temp, store, task_id) = store_with_record("2R7R2R7R2R7R2R7R");
        let store = std::sync::Arc::new(store);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let updater = {
            let store = std::sync::Arc::clone(&store);
            let task_id = task_id.clone();
            std::thread::spawn(move || {
                store
                    .update(&task_id, move |record| {
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        record.submit_error = Some("updated while the writer paused".to_owned());
                    })
                    .unwrap()
            })
        };
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("the update closure runs");

        // While the writer is paused inside the mutation (before serialization/fsync), other
        // readers still reach the index promptly.
        let (read_tx, read_rx) = mpsc::channel();
        let reader = {
            let store = std::sync::Arc::clone(&store);
            let task_id = task_id.clone();
            std::thread::spawn(move || {
                let len = store.len();
                let seen = store.get(&task_id).is_some();
                read_tx.send((len, seen)).unwrap();
            })
        };
        let (len, seen) = read_rx
            .recv_timeout(Duration::from_millis(500))
            .expect("a concurrent read is not blocked by the in-flight update");
        assert_eq!(len, 1);
        assert!(seen);
        reader.join().unwrap();

        release_tx.send(()).unwrap();
        let updated = updater.join().unwrap().expect("updated record");
        assert_eq!(
            updated.submit_error.as_deref(),
            Some("updated while the writer paused")
        );
        assert_eq!(
            store.get(&task_id).unwrap().submit_error.as_deref(),
            Some("updated while the writer paused")
        );

        // The on-disk record keeps the existing canonical task.json layout.
        let dir = store.task_dir(&task_id).unwrap();
        let bytes = std::fs::read(dir.join(TASK_RECORD)).unwrap();
        let on_disk: LocalTaskRecord = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(on_disk, updated);
    }

    /// Two writers serialize with each other: the second update observes the first's write
    /// and the persisted file reflects both mutations.
    #[test]
    fn concurrent_updates_serialize_without_losing_a_write() {
        let (_temp, store, task_id) = store_with_record("3S8S3S8S3S8S3S8S");
        let store = std::sync::Arc::new(store);

        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let first = {
            let store = std::sync::Arc::clone(&store);
            let task_id = task_id.clone();
            std::thread::spawn(move || {
                store
                    .update(&task_id, move |record| {
                        entered_tx.send(()).unwrap();
                        release_rx.recv().unwrap();
                        record.terminal_at_ms = Some(10);
                    })
                    .unwrap()
            })
        };
        entered_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("first update started");

        let second = {
            let store = std::sync::Arc::clone(&store);
            let task_id = task_id.clone();
            std::thread::spawn(move || {
                store
                    .update(&task_id, move |record| {
                        record.terminal_at_ms = Some(record.terminal_at_ms.unwrap_or(0) + 5);
                    })
                    .unwrap()
            })
        };
        // The second update must wait for the first writer rather than read a stale record.
        std::thread::sleep(Duration::from_millis(100));
        release_tx.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();

        let stored = store.get(&task_id).unwrap();
        assert_eq!(
            stored.terminal_at_ms,
            Some(15),
            "the second writer observed the first writer's persisted value"
        );
    }

    /// The maintenance projection carries only retention scalars; prompt snapshots and Task
    /// definitions stay in the index and are never cloned per tick.
    #[test]
    fn maintenance_views_project_retention_without_cloning_record_payloads() {
        let (_temp, store, task_id) = store_with_record("4T9T4T9T4T9T4T9T");
        let big_prompt = "p".repeat(64 * 1024);
        let definition: protocol::TaskDefinition =
            serde_json::from_value(serde_json::json!({"title": "t", "prompt": big_prompt.clone()}))
                .unwrap();
        let snapshot = ClaimContextSnapshot {
            space_id: SpaceId::new("general"),
            worker_id: WorkerId::new("0000000000000001").unwrap(),
            hub_prompt: Some(big_prompt.clone()),
            space_prompt: Some(big_prompt.clone()),
            worker_prompt: Some(big_prompt),
        };
        store
            .update(&task_id, move |record| {
                record.claim_context_snapshot = Some(snapshot);
                record.task_definition = Some(definition);
                record.mark_finish_acked();
                record.terminal_at_ms = Some(1_000);
            })
            .unwrap();

        let boundary = 1_000 + protocol::TASK_ARCHIVE_AFTER_TERMINAL_MS;
        let view = store
            .maintenance_views(boundary)
            .into_iter()
            .find(|view| view.task_id == task_id)
            .expect("the retained Task has a projection");
        assert!(view.settled);
        assert!(view.archive_settled, "a Process Task needs no archive");
        assert!(
            view.archive_probe_due,
            "the probe is due once the terminal stamp reaches the archive delay"
        );
        assert!(
            !view.cleanup_due,
            "cleanup still needs the Hub's archive stamp"
        );
        assert!(!store.maintenance_views(boundary - 1)[0].archive_probe_due);

        store
            .update(&task_id, |record| record.archived_at_ms = Some(1))
            .unwrap();
        let due = store
            .maintenance_views(1 + protocol::TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS)
            .into_iter()
            .find(|view| view.task_id == task_id)
            .expect("the retained Task has a projection");
        assert!(due.cleanup_due);
        assert!(!due.archive_probe_due, "a learned stamp ends probing");
    }
}
