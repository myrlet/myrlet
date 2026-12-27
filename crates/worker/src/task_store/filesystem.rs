//! Loading and canonical path validation for the per-Task store.

use super::store::StoreError;
use super::LocalTaskRecord;
use protocol::TaskId;
use protocol::{verify_private_dir, verify_private_file, MyrletHome};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Name of the Worker-private record inside each Task directory.
pub(super) const TASK_RECORD: &str = "task.json";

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
    verify_private_dir(dir).map_err(|error| StoreError::UnsafeTaskDir {
        path: dir.to_path_buf(),
        reason: error.to_string(),
    })?;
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
    verify_staging_paths(&record)?;
    Ok(Some(record))
}

/// A recovered path is used for both uploads and unlinking confirmed copies.
/// It must name a direct child of this Task's staging directory, even if missing.
pub(super) fn verify_staging_paths(record: &LocalTaskRecord) -> Result<(), StoreError> {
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
pub(super) fn canonical_task_dir(
    tasks_dir: &Path,
    task_id: &TaskId,
) -> Result<PathBuf, StoreError> {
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
