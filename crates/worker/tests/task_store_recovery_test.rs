//! Recovery path safety: `TaskStore::open` and `prune` only ever adopt, write, or remove the
//! verified canonical `worker/tasks/<taskId>/` directory. A symlinked, mismatched, or
//! travsersal entry fails closed instead of being silently skipped or repaired
//! (`authorization.md#transport-and-filesystem-safety`, `storage.md#worker-per-task-directory-and-taskjson`).

#![cfg(unix)]

use std::os::unix::fs::{symlink, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use myrlet_protocol::ExecutorKind;
use myrlet_protocol::{ensure_private_dir, write_private_file_atomic};
use myrlet_protocol::{
    page_text, ClaimContextSnapshot, ContextPrompt, ContextSkill, ContextSkillFile, WorkspaceId,
    MAX_CONTEXT_PAGE_BYTES,
};
use myrlet_protocol::{SlotId, TaskId};
use myrlet_worker::{LocalTaskRecord, StoreError, TaskStore};

mod support;

fn record(tasks: &Path, task: &str) -> LocalTaskRecord {
    let dir = tasks.join(task);
    ensure_private_dir(&dir).unwrap();
    LocalTaskRecord::new(
        TaskId::new(task),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        dir,
    )
}

/// Persist a record's bytes as `task.json` under `dir`, with a private mode.
///
/// The bytes are written to `dir` (always the canonical Task directory the Worker would
/// use) independently of the record's own `taskDir`, so a test can craft a record whose
/// stored path disagrees with where it actually lives.
fn write_record(dir: &Path, record: &LocalTaskRecord) {
    let bytes = serde_json::to_vec(record).unwrap();
    write_private_file_atomic(&dir.join("task.json"), &bytes).unwrap();
}

#[test]
fn claim_context_snapshot_survives_a_worker_restart() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut task = record(&tasks, "task_prompt_context");
    task.claim_context_snapshot = Some(ClaimContextSnapshot {
        workspace_id: WorkspaceId::new("ops"),
        prompts: vec![ContextPrompt {
            name: "ops".into(),
            source: "workspace:ops".into(),
            text: "workspace snapshot".into(),
        }],
        skills: Vec::new(),
    });
    write_record(&task.task_dir, &task);

    let store = TaskStore::open(tasks).expect("restart loads the Task record");
    let loaded = store
        .get(&TaskId::new("task_prompt_context"))
        .expect("Task remains registered");
    assert_eq!(loaded.claim_context_snapshot, task.claim_context_snapshot);
}

#[test]
fn captured_context_pages_and_unopened_skill_files_survive_a_restart() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut task = record(&tasks, "task_context");
    let long_prompt = format!("{}{}", "a".repeat(MAX_CONTEXT_PAGE_BYTES + 20), "é");
    task.claim_context_snapshot = Some(ClaimContextSnapshot {
        workspace_id: WorkspaceId::new("ops"),
        prompts: vec![ContextPrompt {
            name: "review".into(),
            source: "hub".into(),
            text: long_prompt.clone(),
        }],
        skills: vec![ContextSkill {
            name: "review".into(),
            sources: vec!["hub".into(), "workspace:ops".into()],
            description: "Review safely.".into(),
            files: vec![ContextSkillFile {
                path: "references/checklist.md".into(),
                text: "previously unopened checklist".into(),
            }],
        }],
    });
    write_record(&task.task_dir, &task);

    // A new store instance is the restart boundary: no Hub is involved in these reads.
    let store = TaskStore::open(tasks).expect("restart loads the Task record");
    let snapshot = store
        .get(&TaskId::new("task_context"))
        .and_then(|record| record.claim_context_snapshot)
        .expect("snapshot survives restart");
    let text = snapshot.prompts_text(None).expect("effective prompt text");
    let mut pages = Vec::new();
    let mut cursor = None;
    loop {
        let (page, done, next) = page_text(&text, cursor.as_deref()).unwrap();
        pages.push(page);
        if done {
            assert_eq!(next, None);
            break;
        }
        cursor = next;
    }
    assert!(pages.len() > 1, "the long prompt is paged");
    let complete = pages.concat();
    assert!(complete.contains(&long_prompt));
    assert!(complete.trim_end().ends_with('é'));
    assert_eq!(
        snapshot
            .skill_text("review", Some("references/checklist.md"))
            .as_deref(),
        Some("previously unopened checklist")
    );
}

#[test]
fn a_symlinked_task_entry_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    // A real, private Task directory the symlink will point at.
    let target = record(&tasks, "task_real");
    write_record(&target.task_dir, &target);
    // Replace the canonical entry with a symlink to the same directory.
    let canonical = tasks.join("task_real");
    std::fs::remove_dir_all(&canonical).unwrap();
    symlink(&target.task_dir, &canonical).unwrap();

    let error = TaskStore::open(tasks).expect_err("a symlinked Task entry must fail closed");
    assert!(
        matches!(error, StoreError::UnsafeTaskDir { .. }),
        "unexpected error: {error}"
    );
}

#[test]
fn a_non_directory_task_entry_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    // A regular file where a per-Task directory belongs.
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true).mode(0o600);
    {
        use std::io::Write;
        options
            .open(tasks.join("task_file"))
            .unwrap()
            .write_all(b"{}")
            .unwrap();
    }
    let error = TaskStore::open(tasks).expect_err("a non-directory Task entry must fail closed");
    assert!(
        matches!(error, StoreError::UnsafeTaskDir { .. }),
        "unexpected error: {error}"
    );
}

#[test]
fn an_over_permissive_task_directory_fails_closed_without_chmod() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let task = record(&tasks, "task_wide");
    write_record(&task.task_dir, &task);
    std::fs::set_permissions(&task.task_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = TaskStore::open(tasks).expect_err("a 0755 Task directory must fail closed");
    assert!(
        matches!(error, StoreError::UnsafeTaskDir { .. }),
        "unexpected error: {error}"
    );
    // The unsafe mode is reported, never silently repaired.
    let mode = std::fs::metadata(&task.task_dir)
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(
        mode, 0o755,
        "recovery must never chmod an operator-owned path"
    );
}

#[test]
fn a_task_dir_outside_the_root_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut task = record(&tasks, "task_escape");
    // Valid directory, but the stored record points `taskDir` at an external path; the
    // bytes themselves live in the canonical directory.
    let canonical = task.task_dir.clone();
    let external = temp.path().join("elsewhere");
    ensure_private_dir(&external).unwrap();
    task.task_dir = external;
    write_record(&canonical, &task);

    let error = TaskStore::open(tasks).expect_err("an external taskDir must fail closed");
    assert!(
        matches!(error, StoreError::TaskDirMismatch { .. }),
        "unexpected error: {error}"
    );
}

#[test]
fn a_relative_or_traversal_task_dir_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut task = record(&tasks, "task_traverse");
    let canonical = task.task_dir.clone();
    task.task_dir = PathBuf::from("worker/tasks/../../escape");
    write_record(&canonical, &task);

    let error = TaskStore::open(tasks).expect_err("a traversal taskDir must fail closed");
    assert!(
        matches!(error, StoreError::TaskDirMismatch { .. }),
        "unexpected error: {error}"
    );
}

#[test]
fn a_directory_name_and_stored_task_id_mismatch_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    // The directory is `task_other`, but its stored record claims to be `task_claimed`.
    let canonical = tasks.join("task_other");
    ensure_private_dir(&canonical).unwrap();
    let mut task = LocalTaskRecord::new(
        TaskId::new("task_claimed"),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        canonical.clone(),
    );
    task.task_dir = canonical.clone();
    write_record(&canonical, &task);

    let error = TaskStore::open(tasks).expect_err("a directory/ID mismatch must fail closed");
    assert!(
        matches!(error, StoreError::TaskDirMismatch { .. }),
        "unexpected error: {error}"
    );
}

#[test]
fn an_invalid_directory_name_fails_closed() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    // A directory whose name is not a valid Task ID segment.
    let invalid = tasks.join("bad name");
    ensure_private_dir(&invalid).unwrap();

    let error = TaskStore::open(tasks).expect_err("an invalid Task ID segment must fail closed");
    assert!(
        matches!(error, StoreError::InvalidTaskId(_)),
        "unexpected error: {error}"
    );
}

#[test]
fn a_canonical_directory_without_a_record_is_a_defined_recovery_case() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    // The Worker created the directory before launch but crashed before the first write.
    ensure_private_dir(&tasks.join("task_pending")).unwrap();

    let store = TaskStore::open(tasks).expect("an empty canonical Task directory is skipped");
    assert!(
        store.get(&TaskId::new("task_pending")).is_none(),
        "a directory with no task.json retains no record"
    );
}

#[test]
fn prune_removes_only_the_canonical_directory() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let task = record(&tasks, "task_prune");
    write_record(&task.task_dir, &task);
    let store = TaskStore::open(tasks.clone()).unwrap();
    let external = temp.path().join("external");
    ensure_private_dir(&external).unwrap();
    let marker = external.join("keep");
    std::fs::write(&marker, b"keep").unwrap();

    assert!(store.prune(&TaskId::new("task_prune")).unwrap());
    assert!(
        !task.task_dir.exists(),
        "the canonical directory is removed"
    );
    assert!(marker.exists(), "an unrelated external target is untouched");
}

#[test]
fn prune_refuses_a_symlinked_canonical_entry() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let task = record(&tasks, "task_target");
    write_record(&task.task_dir, &task);
    let store = TaskStore::open(tasks.clone()).unwrap();

    // Swap the canonical directory for a symlink pointing at the external target.
    let external = temp.path().join("outside");
    ensure_private_dir(&external).unwrap();
    let marker = external.join("keep");
    std::fs::write(&marker, b"keep").unwrap();
    std::fs::remove_dir_all(&task.task_dir).unwrap();
    symlink(&external, &task.task_dir).unwrap();

    let error = store
        .prune(&TaskId::new("task_target"))
        .expect_err("prune must refuse");
    assert!(
        matches!(error, StoreError::UnsafeTaskDir { .. }),
        "unexpected error: {error}"
    );
    assert!(marker.exists(), "the external target is never removed");
}

#[test]
fn prune_refuses_an_over_permissive_canonical_directory_without_chmod() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let task = record(&tasks, "task_wide_prune");
    write_record(&task.task_dir, &task);
    let store = TaskStore::open(tasks.clone()).unwrap();
    std::fs::set_permissions(&task.task_dir, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = store
        .prune(&TaskId::new("task_wide_prune"))
        .expect_err("prune must refuse a widened Task directory");
    assert!(
        matches!(error, StoreError::UnsafeTaskDir { .. }),
        "unexpected error: {error}"
    );
    assert!(task.task_dir.exists(), "the unsafe directory is retained");
    assert_eq!(
        std::fs::metadata(&task.task_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o755,
        "prune must not silently chmod the operator-owned path"
    );
}
