//! Unit tests for the record shape and the store's write-through concurrency.

use super::*;
use protocol::ensure_private_dir;
use protocol::CancelState;
use protocol::ExecutorKind;
use protocol::ProgressFileDocument;
use protocol::{SlotId, TaskId};
use std::path::PathBuf;
use std::sync::mpsc;
use std::sync::Arc;
use std::time::Duration;

fn store(temp: &tempfile::TempDir) -> (TaskStore, TaskId, PathBuf) {
    ensure_private_dir(&temp.path().join("worker")).unwrap();
    let tasks = temp.path().join("worker/tasks");
    ensure_private_dir(&tasks).unwrap();
    let task_id = TaskId::new("4QWFZ2T2MR7907R3").unwrap();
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

fn record(task: &str) -> LocalTaskRecord {
    record_with_kind(task, ExecutorKind::Process)
}

fn record_with_kind(task: &str, kind: ExecutorKind) -> LocalTaskRecord {
    LocalTaskRecord::new(
        TaskId::new(task).unwrap(),
        SlotId::new("slot-1"),
        kind,
        PathBuf::from(format!("/tmp/{task}")),
    )
}

#[test]
fn failed_write_keeps_work_and_recovery_at_the_last_commit() {
    let temp = tempfile::tempdir().unwrap();
    let (store, id, dir) = store(&temp);
    let before = store.get(&id).unwrap();
    let path = dir.join("task.json");
    let saved = dir.join("saved");
    std::fs::rename(&path, &saved).unwrap();
    std::fs::create_dir(&path).unwrap();

    assert!(store
        .update(&id, |record| record.mark_finish_acked())
        .is_err());
    assert_eq!(store.get(&id).unwrap(), before);
    assert_eq!(store.work_ids(), std::slice::from_ref(&id));

    std::fs::remove_dir(&path).unwrap();
    std::fs::rename(saved, path).unwrap();
    let reopened = TaskStore::open(dir.parent().unwrap().to_owned()).unwrap();
    assert_eq!(reopened.get(&id).unwrap(), before);
    assert_eq!(reopened.work_ids(), [id]);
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

#[test]
fn prune_deletes_trash_outside_the_write_lock() {
    let temp = tempfile::tempdir().unwrap();
    let (store, task_a, dir_a) = store(&temp);
    let task_b = TaskId::new("9A6VXQSWS9MCZ1JH").unwrap();
    let dir_b = dir_a.parent().unwrap().join(task_b.as_str());
    ensure_private_dir(&dir_b).unwrap();
    store
        .register_if_absent(LocalTaskRecord::new(
            task_b.clone(),
            SlotId::new("slot-2"),
            ExecutorKind::Process,
            dir_b,
        ))
        .unwrap();
    let store = Arc::new(store);

    let (blocked_tx, blocked_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let pruner = {
        let store = Arc::clone(&store);
        let task_a = task_a.clone();
        std::thread::spawn(move || {
            store.prune_with(&task_a, move |trash| {
                blocked_tx.send(()).unwrap();
                let _ = release_rx.recv_timeout(Duration::from_secs(10));
                super::filesystem::remove_trash_dir(trash)
            })
        })
    };
    blocked_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("prune reached recursive trash deletion");
    let trash = dir_a
        .parent()
        .unwrap()
        .join(super::filesystem::TRASH_DIR)
        .join(task_a.as_str());
    assert!(
        !dir_a.exists(),
        "the canonical directory is already renamed"
    );
    assert!(
        trash.is_dir(),
        "the renamed directory waits in private trash"
    );
    assert!(
        store.get(&task_a).is_none(),
        "the index entry is already removed"
    );

    assert!(
        store
            .update(&task_a, |record| {
                record.submit_error = Some("late update".to_owned());
            })
            .unwrap()
            .is_none(),
        "an update after the rename observes the removed record"
    );
    assert!(
        !dir_a.exists(),
        "the late update cannot recreate the canonical directory"
    );

    let updated = store
        .update(&task_b, |record| {
            record.submit_error = Some("updated while Task A is deleting".to_owned());
        })
        .unwrap()
        .expect("Task B remains registered");
    assert_eq!(
        updated.submit_error.as_deref(),
        Some("updated while Task A is deleting"),
        "Task B persists while Task A's recursive delete is blocked"
    );

    release_tx.send(()).unwrap();
    assert!(pruner.join().unwrap().unwrap());
    assert!(
        !trash.exists(),
        "the trash directory is removed after release"
    );
}

#[test]
fn open_removes_leftover_trash_after_an_interrupted_prune() {
    let temp = tempfile::tempdir().unwrap();
    ensure_private_dir(&temp.path().join("worker")).unwrap();
    let tasks = temp.path().join("worker/tasks");
    ensure_private_dir(&tasks).unwrap();
    let trash = tasks.join(super::filesystem::TRASH_DIR);
    let leftover = trash.join("4QWFZ2T2MR7907R3");
    ensure_private_dir(&trash).unwrap();
    ensure_private_dir(&leftover).unwrap();
    std::fs::write(leftover.join("events.jsonl"), b"stale").unwrap();

    let store = TaskStore::open(tasks).unwrap();
    assert!(store.is_empty());
    assert!(
        !leftover.exists(),
        "startup removes a directory left in the trash"
    );
    assert!(trash.is_dir(), "the private trash directory is recreated");
}

#[test]
fn open_refuses_a_symlinked_leftover_trash_entry() {
    let temp = tempfile::tempdir().unwrap();
    ensure_private_dir(&temp.path().join("worker")).unwrap();
    let tasks = temp.path().join("worker/tasks");
    ensure_private_dir(&tasks).unwrap();
    let trash = tasks.join(super::filesystem::TRASH_DIR);
    ensure_private_dir(&trash).unwrap();
    let external = temp.path().join("external");
    ensure_private_dir(&external).unwrap();
    let marker = external.join("keep");
    std::fs::write(&marker, b"keep").unwrap();
    std::os::unix::fs::symlink(&external, trash.join("4QWFZ2T2MR7907R3")).unwrap();

    let error = TaskStore::open(tasks).expect_err("a symlinked trash entry must fail closed");
    assert!(
        matches!(error, StoreError::UnsafeTaskDir { .. }),
        "{error:?}"
    );
    assert!(marker.exists(), "the symlink target is never traversed");
}

#[test]
fn non_option_fields_are_required_while_option_fields_stay_optional() {
    let value = serde_json::to_value(record("TEMN0K82QFM8W604")).unwrap();
    for field in [
        "version",
        "groupObservedGone",
        "archiveConfirmed",
        "lifecycle",
    ] {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(field);
        assert!(
            serde_json::from_value::<LocalTaskRecord>(missing).is_err(),
            "a record omitting non-Option field {field} must fail to load"
        );
    }
    for field in [
        "executionRef",
        "finish",
        "resultAckedSha256",
        "resultPending",
        "lastResultObservedMs",
        "cancel",
        "claimContextSnapshot",
        "submitError",
        "terminalAtMs",
    ] {
        let mut missing = value.clone();
        missing.as_object_mut().unwrap().remove(field);
        let loaded: LocalTaskRecord =
            serde_json::from_value(missing).expect("an omitted Option field is None");
        assert_eq!(
            serde_json::to_value(loaded).unwrap().get(field),
            Some(&serde_json::Value::Null)
        );
    }
}

#[test]
fn pending_progress_stores_the_report_instead_of_a_byte_array() {
    let document = ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"Build","status":"running","estimateMin":5}]}"#,
    )
    .unwrap();
    let snapshot = crate::progress_watch::ProgressSnapshot::of(&document).unwrap();
    let pending = PendingProgress::new(2, 4_000, &snapshot);
    let value = serde_json::to_value(&pending).unwrap();
    assert!(value.get("canonical").is_none(), "no byte array is stored");
    assert_eq!(value["report"]["progress"][0]["title"], "Build");
    assert_eq!(value["roundNumber"], 2);
    assert_eq!(pending.report().observed_at_ms, 4_000);
    assert_eq!(pending.report().round_number, 2);
    assert_eq!(pending.report().report, document);
}

#[test]
fn finish_and_cancel_states_are_explicit_and_monotonic() {
    let mut record = record("F6S5JKXKZZ2ZF5YT");
    assert!(!record.finish_pending());
    assert!(!record.finish_acked());

    record.mark_finish_pending();
    assert!(record.finish_pending());
    assert!(!record.finish_acked());
    assert_eq!(serde_json::to_value(&record).unwrap()["finish"], "pending");

    record.mark_finish_acked();
    assert!(!record.finish_pending());
    assert!(record.finish_acked());
    // A late end-of-handling observation never downgrades an accepted Finish.
    record.mark_finish_pending();
    assert!(record.finish_acked());
    assert_eq!(serde_json::to_value(&record).unwrap()["finish"], "acked");

    record.cancel = Some(CancelReport {
        state: CancelState::Uncertain,
        reason: Some("no proof".to_owned()),
        acked: false,
    });
    assert!(!record.settled(), "an unacked cancel keeps the Task open");
    record.cancel.as_mut().unwrap().acked = true;
    assert!(record.settled());

    let value = serde_json::to_value(&record).unwrap();
    assert_eq!(value["cancel"]["state"], "uncertain");
    assert_eq!(value["cancel"]["acked"], true);
    assert!(value.get("cancelReport").is_none());
    assert!(value.get("cancelAcked").is_none());
}

#[test]
fn a_concluded_handling_can_never_accept_another_lifecycle_transition() {
    let mut pending = record("F6S5JKXKZZ2ZF5YT");
    assert!(!pending.lifecycle_concluded());

    pending.mark_finish_pending();
    assert!(
        pending.lifecycle_concluded(),
        "local end of handling precedes the durable Finish"
    );

    let mut acked = record("G7T6KMXMAA3AG6ZW");
    acked.mark_finish_acked();
    assert!(
        acked.lifecycle_concluded(),
        "an accepted Finish accepts no further transition"
    );
}

#[test]
fn a_required_unconfirmed_archive_keeps_the_directory_even_after_finish_is_acked() {
    let mut record = LocalTaskRecord::new(
        TaskId::new("0SEMD2FFR0CXJFQF").unwrap(),
        SlotId::new("slot-1"),
        ExecutorKind::Claude,
        PathBuf::from("/tmp/task_archive"),
    );
    record.mark_finish_acked();
    assert!(record.settled());
    assert!(record.archive_required());
    assert!(
        !record.archive_settled(),
        "a Harness Task is not pruneable until the Hub confirms its archive"
    );

    record.archive_confirmed = true;
    assert!(record.archive_settled());

    // A start failure proves no Harness ran, and a plain process Executor captures no
    // production Harness archive, so neither requires one.
    record.submit_error = Some("spawn failed".to_owned());
    assert!(!record.archive_required());
    let mut process = record_with_kind("YZGJNN4E6SX10E40", ExecutorKind::Process);
    process.mark_finish_acked();
    assert!(!process.archive_required());
    assert!(process.archive_settled());
}

#[test]
fn a_legacy_flat_processing_record_fails_closed() {
    let mut legacy = serde_json::to_value(record("BBJR2P2SDDGRTZB4")).unwrap();
    let object = legacy.as_object_mut().unwrap();
    object.remove("finish");
    object.insert("finishPending".to_owned(), serde_json::json!(true));
    object.insert("finishAcked".to_owned(), serde_json::json!(false));
    object.insert("cancelAcked".to_owned(), serde_json::json!(false));
    assert!(
        serde_json::from_value::<LocalTaskRecord>(legacy).is_err(),
        "an old flat processing record is rejected instead of guessed at"
    );
}

#[test]
fn task_ids_and_len_do_not_clone_full_records() {
    let temp = tempfile::tempdir().unwrap();
    let (store, task_id, _) = store(&temp);
    assert_eq!(store.len(), 1);
    assert_eq!(store.task_ids(), vec![task_id]);
    assert!(!store.is_empty());
}

/// Cleanup needs the Hub archive stamp and the full fixed window; local terminal time alone
/// never makes a directory due.
#[test]
fn cleanup_needs_the_hub_archive_stamp_and_the_exact_72_hour_boundary() {
    let mut task = record("AR4TAAW70CPZEHWG");
    task.mark_finish_acked();
    task.group_observed_gone = true;
    task.terminal_at_ms = Some(1);

    assert!(
        !task.cleanup_due(i64::MAX),
        "a Task without the Hub archive stamp is never due"
    );

    task.archived_at_ms = Some(1_000);
    let boundary = 1_000 + protocol::TASK_LOCAL_CLEANUP_AFTER_ARCHIVE_MS;
    assert!(!task.cleanup_due(boundary - 1), "one millisecond early");
    assert!(task.cleanup_due(boundary), "the exact boundary is due");
    assert!(task.cleanup_due(boundary + 1));
}

/// An unknown local terminal stamp never starts the archive clock; only a terminal stamp at
/// least the fixed 24-hour archive delay old makes the Hub archive-stamp probe due.
#[test]
fn archive_probe_waits_for_a_known_terminal_stamp_and_the_fixed_delay() {
    let mut task = record("AR4TAAW70CPZEHWG");
    task.mark_finish_acked();
    assert!(
        !task.archive_probe_due(i64::MAX),
        "an unknown terminal stamp defers the probe instead of probing immediately"
    );

    task.terminal_at_ms = Some(1_000);
    let boundary = 1_000 + protocol::TASK_ARCHIVE_AFTER_TERMINAL_MS;
    assert!(
        !task.archive_probe_due(boundary - 1),
        "one millisecond early"
    );
    assert!(
        task.archive_probe_due(boundary),
        "the exact boundary is due"
    );
    task.archived_at_ms = Some(boundary);
    assert!(
        !task.archive_probe_due(boundary + 1),
        "a learned archive stamp ends probing"
    );
}

/// Staged Artifact bytes inside the Task directory keep the whole directory; only an empty
/// staging area permits the recursive removal.
#[test]
fn prune_defers_while_staged_artifacts_remain() {
    let temp = tempfile::tempdir().unwrap();
    let (store, task_id, dir) = store(&temp);
    let staging = dir.join("artifacts");
    ensure_private_dir(&staging).unwrap();
    let staged = staging.join("artifact_1");
    std::fs::write(&staged, b"pending bytes").unwrap();

    assert!(
        !store.prune(&task_id).unwrap(),
        "a non-empty Artifact staging directory defers cleanup"
    );
    assert!(dir.exists(), "the Task directory and staged bytes remain");
    assert!(store.get(&task_id).is_some(), "the record is not dropped");

    std::fs::remove_file(&staged).unwrap();
    assert!(
        store.prune(&task_id).unwrap(),
        "an empty staging directory permits cleanup"
    );
    assert!(!dir.exists());
}

/// A symlinked or widened Artifact staging entry fails closed instead of being traversed.
#[test]
fn prune_refuses_a_symlinked_artifact_staging_directory() {
    let temp = tempfile::tempdir().unwrap();
    let (store, task_id, dir) = store(&temp);
    let external = temp.path().join("artifact_target");
    ensure_private_dir(&external).unwrap();
    std::os::unix::fs::symlink(&external, dir.join("artifacts")).unwrap();

    let error = store
        .prune(&task_id)
        .expect_err("a symlinked staging directory must fail closed");
    assert!(
        matches!(error, StoreError::UnsafeTaskDir { .. }),
        "{error:?}"
    );
    assert!(dir.exists(), "nothing is removed");
}

#[test]
fn settled_history_leaves_work_selection_and_pending_writes_reenter() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, id, dir) = store(&tmp);
    assert_eq!(store.work_ids(), std::slice::from_ref(&id));
    store.update(&id, |r| r.mark_finish_acked()).unwrap();
    assert!(store.work_ids().is_empty());
    let store = TaskStore::open(dir.parent().unwrap().into()).unwrap();
    assert_eq!(store.len(), 1);
    assert!(store.work_ids().is_empty());
    store
        .update(&id, |r| {
            r.cancel = Some(CancelReport {
                state: CancelState::Uncertain,
                reason: None,
                acked: false,
            })
        })
        .unwrap();
    assert_eq!(store.pending_cancel(Some(&id)).unwrap().0, id);
    assert_eq!(store.work_ids(), std::slice::from_ref(&id));
    store
        .update(&id, |r| r.cancel.as_mut().unwrap().acked = true)
        .unwrap();
    assert!(store.work_ids().is_empty());
}

#[test]
fn pending_round_facts_keep_the_task_in_the_work_set_after_finish() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, id, _dir) = store(&tmp);
    store
        .update(&id, |record| {
            record.mark_finish_acked();
            record.rounds.push(LocalRound {
                number: 1,
                started_at_ms: 1,
                ended_at_ms: Some(2),
                start_offset: None,
                end_offset: None,
                request_id: None,
                result_text: Some("final answer".to_owned()),
                usage: None,
                tool_duration_ms: None,
                tool_call_count: None,
                tool_error_count: None,
                tool_observed_at_ms: None,
                result_pending: true,
                usage_pending: false,
                tool_pending: false,
            });
        })
        .unwrap();
    assert!(
        !store.get(&id).unwrap().settled(),
        "an unacknowledged Round Result is still owed"
    );
    assert_eq!(store.work_ids(), std::slice::from_ref(&id));

    store
        .update(&id, |record| {
            record.rounds[0].result_pending = false;
            record.rounds[0].usage_pending = true;
        })
        .unwrap();
    assert!(
        !store.get(&id).unwrap().settled(),
        "an unacknowledged Round Usage is still owed"
    );
    assert_eq!(store.work_ids(), std::slice::from_ref(&id));

    store
        .update(&id, |record| record.rounds[0].usage_pending = false)
        .unwrap();
    assert!(store.get(&id).unwrap().settled());
    assert!(store.work_ids().is_empty());
}

#[test]
fn startup_reaps_only_unowned_private_staging_names() {
    let tmp = tempfile::tempdir().unwrap();
    let (store, _id, dir) = store(&tmp);
    let root = dir.join("artifacts");
    ensure_private_dir(&root).unwrap();
    let abandoned = root.join(format!(".staging-{}", protocol::generate_artifact_id()));
    let other = root.join("notes");
    for path in [&abandoned, &other] {
        protocol::write_private_file_atomic(path, b"evidence").unwrap();
    }
    store.reconcile_deliverables().unwrap();
    assert!(!abandoned.exists());
    assert_eq!(std::fs::read(&other).unwrap(), b"evidence");
}

#[test]
fn restart_replays_the_exact_unacknowledged_settlement_in_order() {
    use protocol::{LifecycleEvent, RoundEndReason};
    let temp = tempfile::tempdir().unwrap();
    let (local, id, dir) = store(&temp);
    let settle = LifecycleEvent::Settle {
        round_number: 1,
        reason: RoundEndReason::Closed,
    };
    let saved = local
        .update(&id, |record| {
            record.lifecycle.enqueue(
                LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
                10,
            );
            record.lifecycle.enqueue(settle.clone(), 11);
            record.lifecycle.enqueue(LifecycleEvent::Finish, 12);
            assert!(record.lifecycle.acknowledge(2).is_none());
            assert!(record.lifecycle.acknowledge(1).is_some());
        })
        .unwrap()
        .unwrap();
    let digest = saved.lifecycle.head().unwrap().digest();
    drop(local);
    let reopened = TaskStore::open(dir.parent().unwrap().to_owned()).unwrap();
    reopened
        .update(&id, |record| {
            let head = record.lifecycle.head().unwrap();
            assert_eq!(head.digest(), digest);
            assert_eq!(head.seq, 2);
            assert_eq!(record.lifecycle.acknowledge(2), Some(settle));
            assert!(record.lifecycle.acknowledge(2).is_none());
            assert_eq!(
                record.lifecycle.acknowledge(3),
                Some(LifecycleEvent::Finish)
            );
        })
        .unwrap();
}

#[test]
fn record_layout_stays_version_three_with_optional_executor_name() {
    let record = record("TEMN0K82QFM8W604");
    let value = serde_json::to_value(&record).expect("serialize record");
    assert_eq!(value["version"], 3);
    assert!(
        value.get("executorName").is_none(),
        "an unnamed Executor keeps the existing optional field absent"
    );

    // A version-3 record written before named ACP instances still loads unchanged.
    let decoded: LocalTaskRecord = serde_json::from_value(value.clone()).expect("version 3 record");
    assert_eq!(decoded.version, 3);
    assert_eq!(decoded.executor_name, None);

    let mut named = record;
    named.executor_name = Some("dsh".into());
    let value = serde_json::to_value(&named).expect("serialize named record");
    assert_eq!(value["version"], 3);
    assert_eq!(value["executorName"], "dsh");
    let decoded: LocalTaskRecord = serde_json::from_value(value).expect("named record");
    assert_eq!(decoded.executor_name.as_deref(), Some("dsh"));
}

#[test]
fn recovery_checkpoint_is_optional_for_legacy_records_and_persists_on_the_round() {
    let temp = tempfile::tempdir().unwrap();
    let (store, task_id, dir) = store(&temp);
    let codec = (crate::HarnessKind::Pi.harness().codec)();
    let checkpoint = crate::RecoveryCheckpoint::capture(321, Some((true, false)), &codec);

    store
        .update(&task_id, |record| {
            record.rounds.push(LocalRound {
                start_offset: Some(200),
                end_offset: Some(321),
                ..LocalRound::new(1, 100)
            });
            record.recovery_checkpoint = Some(checkpoint.clone());
        })
        .unwrap();
    drop(store);

    let path = dir.join("task.json");
    let mut persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(persisted["recoveryCheckpoint"]["offset"], 321);
    assert_eq!(persisted["rounds"][0]["endOffset"], 321);

    // A version-3 record written before checkpoints existed still loads and falls
    // back to the byte-zero recovery scan.
    persisted
        .as_object_mut()
        .unwrap()
        .remove("recoveryCheckpoint");
    assert_eq!(persisted["version"], 3);
    let legacy: LocalTaskRecord =
        serde_json::from_value(persisted).expect("legacy version-3 record");
    assert_eq!(legacy.recovery_checkpoint, None);

    let reopened = TaskStore::open(dir.parent().unwrap().to_owned()).unwrap();
    let loaded = reopened.get(&task_id).unwrap();
    assert_eq!(loaded.recovery_checkpoint, Some(checkpoint));
    assert_eq!(loaded.rounds[0].end_offset, Some(321));
}

#[test]
fn legacy_task_definition_kind_is_ignored_when_loading_local_record() {
    let temp = tempfile::tempdir().unwrap();
    let (store, task_id, dir) = store(&temp);
    let definition: protocol::TaskDefinition =
        serde_json::from_value(serde_json::json!({ "title": "Legacy", "prompt": "p" })).unwrap();
    store
        .update(&task_id, |record| {
            record.task_definition = Some(definition);
        })
        .unwrap();
    drop(store);
    let path = dir.join("task.json");
    let mut value: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    value["taskDefinition"]
        .as_object_mut()
        .unwrap()
        .insert("kind".to_owned(), serde_json::json!("execution"));
    protocol::write_private_file_atomic(&path, &serde_json::to_vec(&value).unwrap()).unwrap();

    let reopened = TaskStore::open(dir.parent().unwrap().to_owned()).unwrap();
    let loaded = reopened.get(&task_id).unwrap();
    assert_eq!(loaded.task_definition.unwrap().title, "Legacy");
}

#[cfg(unix)]
#[test]
fn open_rejects_a_symlinked_task_json_without_reading_its_sibling() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let (store, _task_id, dir) = store(&temp);
    let record_path = dir.join("task.json");
    let sibling = dir.join("sibling.json");
    let bytes = std::fs::read(&record_path).unwrap();
    protocol::write_private_file_atomic(&sibling, &bytes).unwrap();
    std::fs::remove_file(&record_path).unwrap();
    symlink(&sibling, &record_path).unwrap();
    drop(store);

    let error = TaskStore::open(dir.parent().unwrap().to_path_buf())
        .expect_err("a symlinked task.json must fail closed");
    assert!(matches!(error, StoreError::Io { .. }), "{error}");
}

#[cfg(unix)]
#[test]
fn open_rejects_a_fifo_task_json_without_blocking() {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let temp = tempfile::tempdir().unwrap();
    let (store, _task_id, dir) = store(&temp);
    let record_path = dir.join("task.json");
    std::fs::remove_file(&record_path).unwrap();
    let path_c = CString::new(record_path.as_os_str().as_bytes()).unwrap();
    // SAFETY: `path_c` is a valid NUL-terminated path in a live temporary directory.
    assert_eq!(unsafe { libc::mkfifo(path_c.as_ptr(), 0o600) }, 0);
    let tasks_dir = dir.parent().unwrap().to_path_buf();
    drop(store);

    let (sender, receiver) = mpsc::channel();
    let opener = std::thread::spawn(move || {
        let _ = sender.send(TaskStore::open(tasks_dir).is_err());
    });
    assert!(
        receiver
            .recv_timeout(Duration::from_secs(2))
            .expect("TaskStore::open blocked on a FIFO task.json"),
        "a FIFO task.json must fail closed"
    );
    opener.join().unwrap();
}

#[test]
fn open_rejects_an_oversized_task_json() {
    use std::os::unix::fs::OpenOptionsExt;

    let temp = tempfile::tempdir().unwrap();
    let (store, _task_id, dir) = store(&temp);
    let record_path = dir.join("task.json");
    std::fs::remove_file(&record_path).unwrap();
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&record_path)
        .unwrap();
    file.set_len(super::filesystem::MAX_TASK_RECORD_BYTES as u64 + 1)
        .unwrap();
    drop(file);
    drop(store);

    let error = TaskStore::open(dir.parent().unwrap().to_path_buf())
        .expect_err("an oversized task.json must fail closed");
    let StoreError::Io { source, .. } = error else {
        panic!("unexpected error: {error}");
    };
    assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
    assert!(source.to_string().contains("exceeds"), "{source}");
}

#[test]
fn write_rejects_an_oversized_task_record_without_replacing_the_previous_file() {
    let temp = tempfile::tempdir().unwrap();
    let (store, task_id, dir) = store(&temp);
    let record_path = dir.join("task.json");
    let before = std::fs::read(&record_path).unwrap();

    let error = store
        .update(&task_id, |record| {
            record.submit_error = Some("x".repeat(super::filesystem::MAX_TASK_RECORD_BYTES));
        })
        .expect_err("an over-cap record must not replace task.json");
    let StoreError::Io { source, .. } = error else {
        panic!("unexpected error: {error}");
    };
    assert_eq!(source.kind(), std::io::ErrorKind::InvalidData);
    assert!(source.to_string().contains("exceeds"), "{source}");
    assert_eq!(
        std::fs::read(&record_path).unwrap(),
        before,
        "the previous task.json remains intact"
    );
    assert_eq!(
        store.get(&task_id).unwrap().submit_error,
        None,
        "the in-memory record remains unchanged"
    );
}
