//! Persistence and directory maintenance for the per-Task store.

use super::store::StoreError;
use super::LocalTaskRecord;
use protocol::TaskId;
use protocol::{ensure_private_dir, verify_private_dir, verify_private_file, MyrletHome};
use std::collections::HashSet;
use std::io::Read;
use std::path::{Path, PathBuf};

/// Name of the Worker-private record inside each Task directory.
pub(super) const TASK_RECORD: &str = "task.json";

/// Maximum serialized `task.json` size accepted on restart.
pub(super) const MAX_TASK_RECORD_BYTES: usize = 4 * 1024 * 1024;

fn record_too_large(path: &Path) -> StoreError {
    StoreError::Io {
        path: path.to_path_buf(),
        source: std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("task record exceeds {MAX_TASK_RECORD_BYTES} bytes"),
        ),
    }
}

/// Name of the private directory that holds Task directories renamed for deferred deletion.
pub(super) const TRASH_DIR: &str = ".trash";

/// Outcome of moving one Task directory out of the canonical `worker/tasks/` root.
pub(super) enum TrashOutcome {
    /// Staged Artifact bytes still block retention; the record stays.
    Deferred,
    /// The canonical directory was already absent.
    Absent,
    /// The directory now lives at this private trash path and can be deleted off-lock.
    Trashed(PathBuf),
}

/// Remove leftover Task directories left in the private trash by a process that stopped
/// between the atomic rename and recursive deletion.
pub(super) fn clean_trash(tasks_dir: &Path) -> Result<(), StoreError> {
    let trash = ensure_trash_dir(tasks_dir)?;
    for entry in std::fs::read_dir(&trash).map_err(|source| StoreError::Io {
        path: trash.clone(),
        source,
    })? {
        let path = entry
            .map_err(|source| StoreError::Io {
                path: trash.clone(),
                source,
            })?
            .path();
        let Some(name) = path.file_name().and_then(std::ffi::OsStr::to_str) else {
            return Err(StoreError::UnsafeTaskDir {
                path,
                reason: "trash entry name is not valid UTF-8".to_string(),
            });
        };
        TaskId::new(name).map_err(|_| StoreError::InvalidTaskId(name.to_string()))?;
        remove_trash_dir(&path)?;
    }
    Ok(())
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
pub(super) fn load_record(
    tasks_dir: &Path,
    dir: &Path,
) -> Result<Option<LocalTaskRecord>, StoreError> {
    let Some(name) = dir.file_name().and_then(|name| name.to_str()) else {
        return Err(StoreError::UnsafeTaskDir {
            path: dir.to_path_buf(),
            reason: "Task entry name is not valid UTF-8".to_string(),
        });
    };
    // The directory name must be a valid Task ID segment, and the entry must never resolve
    // through a symlink nor be anything but an owner-only directory.
    let task_id = TaskId::new(name).map_err(|_| StoreError::InvalidTaskId(name.to_string()))?;
    verify_task_dir(dir)?;
    let expected = canonical_task_dir(tasks_dir, &task_id)?;
    if dir != expected {
        return Err(StoreError::TaskDirMismatch {
            task_id,
            found: dir.to_path_buf(),
            expected,
        });
    }
    let record_path = dir.join(TASK_RECORD);
    let file = match crate::private_file::open_private_readonly(&record_path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(StoreError::Io {
                path: record_path,
                source,
            })
        }
    };
    let mut bytes = Vec::new();
    file.take(MAX_TASK_RECORD_BYTES as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| StoreError::Io {
            path: record_path.clone(),
            source,
        })?;
    if bytes.len() > MAX_TASK_RECORD_BYTES {
        return Err(record_too_large(&record_path));
    }
    let mut value: serde_json::Value =
        serde_json::from_slice(&bytes).map_err(|source| StoreError::Record {
            path: record_path.clone(),
            source,
        })?;
    // Pre-release records stored TaskDefinition.kind. The wire contract still rejects it;
    // only this persisted local definition drops the legacy discriminator before decoding.
    if let Some(definition) = value
        .get_mut("taskDefinition")
        .and_then(serde_json::Value::as_object_mut)
    {
        definition.remove("kind");
    }
    let record: LocalTaskRecord =
        serde_json::from_value(value).map_err(|source| StoreError::Record {
            path: record_path.clone(),
            source,
        })?;
    // Only the current on-disk layout is accepted. An older or unknown format is rejected
    // safely instead of being guessed at (`storage.md#worker-per-task-directory-and-taskjson`).
    if record.version != super::record::RECORD_VERSION {
        return Err(StoreError::UnsupportedRecordVersion {
            path: record_path,
            found: record.version,
            expected: super::record::RECORD_VERSION,
        });
    }
    // The stored identity and `taskDir` must agree with the directory name and the
    // canonical private path derived from `tasks_dir`; any mismatch fails closed.
    if record.task_id != task_id || record.task_dir != expected {
        return Err(StoreError::TaskDirMismatch {
            task_id,
            found: record.task_dir,
            expected,
        });
    }
    verify_staging_paths(&record)?;
    Ok(Some(record))
}

/// A recovered path is used for both uploads and unlinking confirmed copies.
/// It must name a direct child of this Task's staging directory, even if missing.
fn verify_staging_paths(record: &LocalTaskRecord) -> Result<(), StoreError> {
    if record.deliverable_artifacts.is_empty() {
        return Ok(());
    }
    let dir = super::TaskPaths::new(&record.task_dir).artifacts_dir();
    let mut copies = HashSet::new();
    for artifact in &record.deliverable_artifacts {
        let path = &artifact.staged_path;
        if path.parent() != Some(dir.as_path()) || path.file_name().is_none() {
            return Err(StoreError::UnsafeTaskDir {
                path: dir,
                reason: "Artifact copy is outside this Task's staging directory".into(),
            });
        }
        // A confirmed entry must never release a copy still owned by another entry.
        if !copies.insert(path) {
            return Err(StoreError::UnsafeTaskDir {
                path: path.clone(),
                reason: "multiple Artifacts reference the same staging copy".into(),
            });
        }
    }
    Ok(())
}

/// The canonical private Task directory, derived through the protocol's `MyrletHome` layout.
///
/// The ID must be one safe segment, so the result never escapes the Task root. The supplied
/// root must itself be the canonical `worker/tasks/` directory of its Myrlet home.
fn canonical_task_dir(tasks_dir: &Path, task_id: &TaskId) -> Result<PathBuf, StoreError> {
    let Some(root) = tasks_dir.parent().and_then(Path::parent) else {
        return Err(StoreError::UnsafeTaskDir {
            path: tasks_dir.to_path_buf(),
            reason: "Task root is not a `<home>/worker/tasks` directory".to_string(),
        });
    };
    let home = MyrletHome::resolve(Some(root))?;
    let canonical_root = home.worker_tasks_dir();
    if canonical_root != tasks_dir {
        return Err(StoreError::UnsafeTaskDir {
            path: tasks_dir.to_path_buf(),
            reason: format!(
                "Task root is not the canonical Myrlet tasks directory {}",
                canonical_root.display()
            ),
        });
    }
    Ok(home.worker_task_dir(task_id))
}

/// Persist one record under its canonical private directory.
pub(super) fn write_record(tasks_dir: &Path, record: &LocalTaskRecord) -> Result<(), StoreError> {
    // A record may never carry a `taskDir` that differs from its canonical private
    // directory; a recovered record is re-validated before it can be written back.
    let expected = canonical_task_dir(tasks_dir, &record.task_id)?;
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
    if bytes.len() > MAX_TASK_RECORD_BYTES {
        return Err(record_too_large(&path));
    }
    protocol::write_private_file_atomic(&path, &bytes)?;
    Ok(())
}

fn verify_task_dir(dir: &Path) -> Result<(), StoreError> {
    verify_private_dir(dir).map_err(|error| StoreError::UnsafeTaskDir {
        path: dir.to_path_buf(),
        reason: error.to_string(),
    })
}

/// Missing directories are allowed during startup and retention. Check the entry
/// type without following links before the caller verifies its private mode.
fn directory_present(dir: &Path, symlink: &str, non_directory: &str) -> Result<bool, StoreError> {
    let reason = match std::fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.file_type().is_symlink() => symlink,
        Ok(metadata) if !metadata.is_dir() => non_directory,
        Ok(_) => return Ok(true),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(source) => {
            return Err(StoreError::Io {
                path: dir.to_owned(),
                source,
            })
        }
    };
    Err(StoreError::UnsafeTaskDir {
        path: dir.to_owned(),
        reason: reason.into(),
    })
}

pub(super) fn reconcile_staging(record: &LocalTaskRecord) -> Result<(), StoreError> {
    let dir = super::TaskPaths::new(&record.task_dir).artifacts_dir();
    if !directory_present(
        &dir,
        "refusing to use a symlinked Artifact staging directory",
        "Artifact staging entry is not a directory",
    )? {
        return Ok(());
    }
    verify_private_dir(&dir)?;
    // Validate every referenced copy before unlinking anything. Missing copies
    // still need Hub reconciliation.
    let artifacts = &record.deliverable_artifacts;
    for artifact in artifacts {
        verify_private_file(&artifact.staged_path)?;
    }

    // Only task.json publishes a copy. Reap interrupted writes with Worker-owned names.
    let entries = std::fs::read_dir(&dir).map_err(|source| StoreError::Io { path: dir, source })?;
    for item in entries.flatten() {
        let path = item.path();
        if is_staging_name(&item.file_name())
            && !artifacts.iter().any(|a| a.staged_path == path)
            && verify_private_file(&path).is_ok()
        {
            let _ = std::fs::remove_file(path);
        }
    }
    for artifact in artifacts.iter().filter(|a| a.confirmed) {
        let _ = std::fs::remove_file(&artifact.staged_path);
    }
    Ok(())
}

fn is_staging_name(name: &std::ffi::OsStr) -> bool {
    name.to_str()
        .and_then(|s| s.strip_prefix(".staging-art_"))
        .is_some_and(|s| {
            s.len() == 32
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
}

fn ensure_trash_dir(tasks_dir: &Path) -> Result<PathBuf, StoreError> {
    let trash = tasks_dir.join(TRASH_DIR);
    ensure_private_dir(&trash)?;
    Ok(trash)
}

/// Verify the canonical Task directory is safe to prune, then atomically rename it into the
/// private trash directory. The caller holds the store's write serialization, so no
/// concurrent update can reopen the canonical path between verification and rename.
pub(super) fn trash_task_dir(tasks_dir: &Path, dir: &Path) -> Result<TrashOutcome, StoreError> {
    // Re-verify the exact canonical entry immediately before removal: a symlinked,
    // non-directory, or over-permissive path is never traversed or `remove_dir_all`-ed.
    if directory_present(
        dir,
        "refusing to prune a symlinked Task directory",
        "refusing to prune a non-directory Task entry",
    )? {
        verify_task_dir(dir)?;
    } else {
        return Ok(TrashOutcome::Absent);
    }
    // Defer cleanup while any staged bytes might still be owed to the Hub.
    let staging = super::TaskPaths::new(dir).artifacts_dir();
    if directory_present(
        &staging,
        "refusing to traverse a symlinked Artifact staging directory",
        "Artifact staging path is not a directory",
    )? {
        verify_task_dir(&staging)?;
        let first = std::fs::read_dir(&staging)
            .and_then(|mut entries| entries.next().transpose())
            .map_err(|source| StoreError::Io {
                path: staging,
                source,
            })?;
        if first.is_some() {
            return Ok(TrashOutcome::Deferred);
        }
    }

    let trash = ensure_trash_dir(tasks_dir)?;
    let name = dir.file_name().ok_or_else(|| StoreError::UnsafeTaskDir {
        path: dir.to_path_buf(),
        reason: "Task directory has no file name".to_string(),
    })?;
    let target = trash.join(name);
    match std::fs::rename(dir, &target) {
        Ok(()) => Ok(TrashOutcome::Trashed(target)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(TrashOutcome::Absent),
        Err(source) => Err(StoreError::Io {
            path: dir.to_path_buf(),
            source,
        }),
    }
}

/// Recursively delete one Task directory that has already been moved into the private trash.
pub(super) fn remove_trash_dir(path: &Path) -> Result<(), StoreError> {
    verify_task_dir(path)?;
    match std::fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StoreError::Io {
            path: path.to_path_buf(),
            source,
        }),
    }
}
