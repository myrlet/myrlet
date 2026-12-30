//! Local Deliverable staging, settling, and recovery (`storage.md`, `deliverables.md`).

#![cfg(unix)]

use std::path::{Path, PathBuf};

use execution::{LocalTaskRecord, PendingArtifact, PendingLink, TaskStore};
use protocol::{ensure_private_dir, write_private_file_atomic, ExecutorKind, SlotId, TaskId};

mod support;

fn task_record(tasks: &Path, id: &str) -> LocalTaskRecord {
    let dir = tasks.join(id);
    ensure_private_dir(&dir).unwrap();
    LocalTaskRecord::new(
        TaskId::new(id).unwrap(),
        SlotId::new("slot-1"),
        ExecutorKind::Process,
        dir,
    )
}

fn persist(record: &LocalTaskRecord) {
    let bytes = serde_json::to_vec(record).unwrap();
    write_private_file_atomic(&record.task_dir.join("task.json"), &bytes).unwrap();
}

fn staged_file(record: &LocalTaskRecord, artifact_id: &str, bytes: &[u8]) -> PathBuf {
    let artifacts = record.task_dir.join("artifacts");
    ensure_private_dir(&artifacts).unwrap();
    let path = artifacts.join(artifact_id);
    write_private_file_atomic(&path, bytes).unwrap();
    path
}

fn artifact(id: &str, staged_path: PathBuf, confirmed: bool) -> PendingArtifact {
    PendingArtifact {
        artifact_id: id.into(),
        name: format!("{id}.txt"),
        media_type: None,
        size_bytes: 1,
        sha256: protocol::sha256_hex(b"x"),
        source_round_number: None,
        staged_path,
        confirmed,
        remove_pending: false,
    }
}

fn link(id: &str, registered: bool, remove_pending: bool) -> PendingLink {
    PendingLink {
        link_id: id.into(),
        title: None,
        url: "https://example.com".into(),
        source_round_number: None,
        registered,
        remove_pending,
    }
}

#[test]
fn a_pending_artifact_or_link_blocks_settling() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut record = task_record(&tasks, "1NX31PPY64ZH05E2");
    record.mark_finish_acked();

    assert!(
        record.settled(),
        "an acknowledged Finish with nothing owed settles"
    );

    let path = staged_file(&record, "art_pending", b"x");
    record
        .deliverable_artifacts
        .push(artifact("art_pending", path, false));
    assert!(!record.settled(), "an unconfirmed Artifact blocks cleanup");

    record.deliverable_artifacts[0].confirmed = true;
    assert!(
        record.settled(),
        "a confirmed Artifact no longer blocks cleanup"
    );

    record.deliverable_artifacts[0].remove_pending = true;
    assert!(
        !record.settled(),
        "an unacknowledged removal blocks cleanup"
    );

    record.deliverable_artifacts.clear();
    record
        .deliverable_links
        .push(link("lnk_pending", false, false));
    assert!(!record.settled(), "an unregistered Link blocks cleanup");
    record.deliverable_links[0].registered = true;
    assert!(record.settled());
    record.deliverable_links[0].remove_pending = true;
    assert!(!record.settled());
}

#[test]
fn recovery_rejects_a_copy_owned_by_another_task_before_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut owner = task_record(&tasks, "5TAK5W8A35EV69NH");
    let copy = staged_file(&owner, "art_pending", b"pending");
    owner
        .deliverable_artifacts
        .push(artifact("art_pending", copy.clone(), false));
    persist(&owner);

    let mut other = task_record(&tasks, "9A6VXQSWS9MCZ1JH");
    staged_file(&other, "art_other", b"unrelated");
    other
        .deliverable_artifacts
        .push(artifact("art_wrong", copy.clone(), true));
    persist(&other);

    let recovered = TaskStore::open(tasks).and_then(|store| store.reconcile_deliverables());
    assert_eq!(std::fs::read(copy).unwrap(), b"pending");
    assert!(recovered.is_err());
}

#[test]
fn duplicate_staging_paths_are_rejected_before_persistence_or_cleanup() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut record = task_record(&tasks, "1NX31PPY64ZH05E2");
    let copy = staged_file(&record, "art_pending", b"pending");
    record
        .deliverable_artifacts
        .push(artifact("art_pending", copy.clone(), false));
    let store = TaskStore::open(tasks.clone()).unwrap();
    store.register_if_absent(record.clone()).unwrap();
    let duplicate = artifact("art_confirmed", copy.clone(), true);
    assert!(store
        .update(&record.task_id, |r| r
            .deliverable_artifacts
            .push(duplicate.clone()))
        .is_err());
    drop(store);
    let store = TaskStore::open(tasks.clone()).unwrap();
    assert_eq!(
        store
            .get(&record.task_id)
            .unwrap()
            .deliverable_artifacts
            .len(),
        1
    );
    drop(store);

    record.deliverable_artifacts.push(duplicate);
    persist(&record);
    assert!(TaskStore::open(tasks).is_err());
    assert_eq!(std::fs::read(copy).unwrap(), b"pending");
}

#[test]
fn rejected_staging_update_does_not_replace_the_durable_record() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let record = task_record(&tasks, "5TAK5W8A35EV69NH");
    let id = record.task_id.clone();
    let store = TaskStore::open(tasks.clone()).unwrap();
    store.register_if_absent(record).unwrap();
    let update = store.update(&id, |record| {
        let invalid = record.task_dir.join("artifacts/../result.md");
        record
            .deliverable_artifacts
            .push(artifact("art_pending", invalid, false));
    });
    assert!(update.is_err());
    assert!(store.get(&id).unwrap().deliverable_artifacts.is_empty());
    let reopened = TaskStore::open(tasks).unwrap();
    assert!(reopened.get(&id).unwrap().deliverable_artifacts.is_empty());
}

#[test]
fn recovery_rejects_a_symlinked_staged_copy_without_unlinking_it() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut record = task_record(&tasks, "5TAK5W8A35EV69NH");
    let original = staged_file(&record, "art_original", b"keep");
    let link = original.with_file_name("art_link");
    std::os::unix::fs::symlink(&original, &link).unwrap();
    record
        .deliverable_artifacts
        .push(artifact("art_link", link.clone(), true));
    persist(&record);

    let recovered = TaskStore::open(tasks).and_then(|store| store.reconcile_deliverables());
    assert!(link.is_symlink());
    assert!(recovered.is_err());
}

#[test]
fn recovery_rejects_a_non_regular_referenced_staged_copy() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut record = task_record(&tasks, "5TAK5W8A35EV69NH");
    let staging = record.task_dir.join("artifacts");
    ensure_private_dir(&staging).unwrap();
    let staged = staging.join(".staging-art_directory");
    ensure_private_dir(&staged).unwrap();
    record
        .deliverable_artifacts
        .push(artifact("art_directory", staged.clone(), true));
    persist(&record);

    let recovered = TaskStore::open(tasks).and_then(|store| store.reconcile_deliverables());
    assert!(recovered.is_err());
    assert!(staged.is_dir(), "an unsafe staging entry is not removed");
}

#[test]
fn recovery_releases_confirmed_copies_and_keeps_abandoned_staging() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut record = task_record(&tasks, "5TAK5W8A35EV69NH");
    record.mark_finish_acked();
    let staged = staged_file(&record, "art_kept", b"keep");
    record
        .deliverable_artifacts
        .push(artifact("art_kept", staged.clone(), false));
    // A pending intent whose staged copy is missing is kept for the next Hub sync, which
    // confirms it if the Hub already holds the bytes or discards it otherwise.
    record.deliverable_artifacts.push(artifact(
        "art_missing",
        record.task_dir.join("artifacts").join("art_missing"),
        false,
    ));
    // A confirmed Artifact's staged copy is released after Hub confirmation.
    let confirmed = staged_file(&record, "art_confirmed", b"done");
    record
        .deliverable_artifacts
        .push(artifact("art_confirmed", confirmed.clone(), true));
    // An unreferenced staging file is left in place: cleanup is conservative, and the
    // non-empty directory defers Task-directory removal.
    let orphan = record.task_dir.join("artifacts").join("orphan");
    std::fs::write(&orphan, b"orphan").unwrap();
    persist(&record);

    let store = TaskStore::open(tasks).expect("reopen");
    store.reconcile_deliverables().expect("reconcile");

    let loaded = store
        .get(&TaskId::new("5TAK5W8A35EV69NH").unwrap())
        .expect("record");
    assert_eq!(
        loaded
            .deliverable_artifacts
            .iter()
            .map(|artifact| artifact.artifact_id.as_str())
            .collect::<Vec<_>>(),
        vec!["art_kept", "art_missing", "art_confirmed"]
    );
    assert!(staged.exists(), "the referenced staged copy is retained");
    assert!(
        !confirmed.exists(),
        "a confirmed Artifact releases its staged copy"
    );
    assert!(orphan.exists(), "an abandoned staging file is retained");
    assert!(
        !loaded.settled(),
        "the retained pending Artifact still blocks cleanup"
    );
}

#[test]
fn a_confirmed_only_record_can_be_pruned_after_recovery() {
    let temp = tempfile::tempdir().unwrap();
    let tasks = support::tasks_dir(temp.path());
    let mut record = task_record(&tasks, "9A6VXQSWS9MCZ1JH");
    record.mark_finish_acked();
    let staged = staged_file(&record, "art_done", b"x");
    record
        .deliverable_artifacts
        .push(artifact("art_done", staged, true));
    persist(&record);

    let store = TaskStore::open(tasks).expect("reopen");
    store.reconcile_deliverables().expect("reconcile");
    assert!(store
        .get(&TaskId::new("9A6VXQSWS9MCZ1JH").unwrap())
        .is_some_and(|record| record.settled()));
    assert!(
        store
            .prune(&TaskId::new("9A6VXQSWS9MCZ1JH").unwrap())
            .expect("prune"),
        "a settled Task directory is removable"
    );
}
