//! Idempotent per-Task registration in the durable `TaskStore`.

use std::path::Path;

use execution::{CancelReport, LocalTaskRecord, TaskStore};
use protocol::{CancelState, ExecutorKind, SlotId, TaskId};

fn record(root: &Path, task: &str, slot: &str) -> LocalTaskRecord {
    let dir = root.join(task);
    protocol::ensure_private_dir(&dir).unwrap();
    LocalTaskRecord::new(
        TaskId::new(task).unwrap(),
        SlotId::new(slot),
        ExecutorKind::Process,
        dir,
    )
}

#[test]
fn task_store_registration_is_idempotent_durable_and_write_through() {
    let temp = tempfile::tempdir().unwrap();
    let store = TaskStore::open(crate::support::tasks_dir(temp.path())).unwrap();
    let first = record(
        temp.path().join("worker/tasks").as_path(),
        "R1DX502S605EFK24",
        "slot-1",
    );

    assert!(store.register_if_absent(first.clone()).unwrap());
    assert!(
        !store.register_if_absent(first.clone()).unwrap(),
        "a replayed claim must not re-register"
    );
    assert!(store
        .get(&TaskId::new("R1DX502S605EFK24").unwrap())
        .is_some());
    assert!(store
        .get(&TaskId::new("JP3NNY6X99SFGSGR").unwrap())
        .is_none());

    store
        .update(&TaskId::new("R1DX502S605EFK24").unwrap(), |record| {
            record.mark_finish_pending();
            record.executor_kind = ExecutorKind::Claude;
        })
        .unwrap();

    // A second store instance sees the same durable state (restart path).
    let reopened = TaskStore::open(crate::support::tasks_dir(temp.path())).unwrap();
    let loaded = reopened.load_all();
    assert_eq!(loaded.len(), 1);
    assert!(loaded[0].finish_pending());
    assert_eq!(loaded[0].executor_kind, ExecutorKind::Claude);

    // The record lives at `worker/tasks/<taskId>/task.json`, mode `0600`.
    let path = temp.path().join("worker/tasks/R1DX502S605EFK24/task.json");
    assert!(path.exists(), "the record sits in the per-Task directory");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600, "task.json is owner-only");
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700, "the Task directory is owner-only");
    }
}

#[test]
fn a_failed_disk_write_leaves_the_in_memory_record_unchanged() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("worker/tasks").to_path_buf();
    let store = TaskStore::open(crate::support::tasks_dir(temp.path())).unwrap();
    store
        .register_if_absent(record(&root, "R1DX502S605EFK24", "slot-1"))
        .unwrap();
    let record_path = root.join("R1DX502S605EFK24/task.json");
    let before = std::fs::read(&record_path).unwrap();

    // A non-empty directory at the destination makes the atomic `rename` fail for real.
    std::fs::remove_file(&record_path).unwrap();
    std::fs::create_dir(&record_path).unwrap();
    let result = store.update(&TaskId::new("R1DX502S605EFK24").unwrap(), |record| {
        record.mark_finish_pending();
        record.round_progress_mut(1).acked_sha256 = Some("deadbeef".to_owned());
    });
    assert!(result.is_err(), "a failed write is reported, not ignored");
    let unchanged = store
        .get(&TaskId::new("R1DX502S605EFK24").unwrap())
        .unwrap();
    assert!(
        !unchanged.finish_pending(),
        "memory never claims state that was not durably written"
    );
    assert_eq!(
        unchanged
            .round_progress(1)
            .and_then(|state| state.acked_sha256.as_deref()),
        None
    );

    // Restoring the path (private mode included) lets the same update succeed.
    std::fs::remove_dir(&record_path).unwrap();
    protocol::write_private_file_atomic(&record_path, &before).unwrap();
    store
        .update(&TaskId::new("R1DX502S605EFK24").unwrap(), |record| {
            record.round_progress_mut(1).acked_sha256 = Some("cafebabe".to_owned())
        })
        .unwrap()
        .expect("registered Task");
    assert_eq!(
        store
            .get(&TaskId::new("R1DX502S605EFK24").unwrap())
            .unwrap()
            .round_progress(1)
            .and_then(|state| state.acked_sha256.as_deref()),
        Some("cafebabe")
    );
}

#[test]
fn a_no_op_update_does_not_rewrite_task_json() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("worker/tasks").to_path_buf();
    let store = TaskStore::open(crate::support::tasks_dir(temp.path())).unwrap();
    store
        .register_if_absent(record(&root, "R1DX502S605EFK24", "slot-1"))
        .unwrap();
    let record_path = root.join("R1DX502S605EFK24/task.json");
    let before = std::fs::read(&record_path).unwrap();
    // An atomic write replaces the file, so even a rewrite with identical bytes gets a new
    // inode on Unix. It is the strongest cheap signal that no write happened at all.
    #[cfg(unix)]
    let before_ino = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&record_path).unwrap().ino()
    };

    let unchanged = store
        .update(&TaskId::new("R1DX502S605EFK24").unwrap(), |_record| {})
        .unwrap()
        .expect("registered Task");
    assert!(!unchanged.finish_pending());
    assert_eq!(std::fs::read(&record_path).unwrap(), before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        assert_eq!(
            std::fs::metadata(&record_path).unwrap().ino(),
            before_ino,
            "a no-op poll never rewrites task.json"
        );
    }
}

#[test]
fn a_slot_stays_occupied_until_finish_is_acked_or_the_group_is_gone() {
    let temp = tempfile::tempdir().unwrap();
    let store = TaskStore::open(crate::support::tasks_dir(temp.path())).unwrap();
    store
        .register_if_absent(record(
            temp.path().join("worker/tasks").as_path(),
            "R1DX502S605EFK24",
            "slot-1",
        ))
        .unwrap();
    assert_eq!(store.occupied_slots(), vec![SlotId::new("slot-1")]);

    // A local observation that the group is gone frees the Slot before any Finish ack.
    store
        .update(&TaskId::new("R1DX502S605EFK24").unwrap(), |record| {
            record.group_observed_gone = true
        })
        .unwrap();
    assert!(
        store.occupied_slots().is_empty(),
        "a gone group frees the Slot"
    );

    // An unacknowledged Finish alone does not free it.
    store
        .update(&TaskId::new("R1DX502S605EFK24").unwrap(), |record| {
            record.group_observed_gone = false;
            record.mark_finish_pending();
        })
        .unwrap();
    assert_eq!(store.occupied_slots(), vec![SlotId::new("slot-1")]);
    store
        .update(&TaskId::new("R1DX502S605EFK24").unwrap(), |record| {
            record.mark_finish_acked()
        })
        .unwrap();
    assert!(
        store.occupied_slots().is_empty(),
        "an acked Finish frees the Slot"
    );
}

#[test]
fn cancel_answers_do_not_release_a_protected_claim_before_termination_is_proven() {
    let temp = tempfile::tempdir().unwrap();
    let store = TaskStore::open(crate::support::tasks_dir(temp.path())).unwrap();
    let task_id = TaskId::new("R1DX502S605EFK24").unwrap();
    store
        .register_if_absent(record(
            temp.path().join("worker/tasks").as_path(),
            task_id.as_str(),
            "slot-1",
        ))
        .unwrap();

    for state in [CancelState::Confirmed, CancelState::Uncertain] {
        store
            .update(&task_id, |record| {
                record.cancel = Some(CancelReport {
                    state,
                    reason: Some("cancel".to_owned()),
                    acked: false,
                });
            })
            .unwrap();
        assert_eq!(
            store.occupied_slots(),
            [SlotId::new("slot-1")],
            "an unacknowledged {state:?} answer retains the claim"
        );
        store
            .update(&task_id, |record| {
                record.cancel.as_mut().unwrap().acked = true;
            })
            .unwrap();
        assert_eq!(
            store.occupied_slots(),
            [SlotId::new("slot-1")],
            "an acknowledged {state:?} answer alone proves no termination"
        );
    }

    store
        .update(&task_id, |record| {
            record.group_observed_gone = true;
        })
        .unwrap();
    assert!(store.occupied_slots().is_empty());
}
