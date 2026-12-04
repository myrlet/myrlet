//! Worker core contracts: idempotent per-Task registration, bounded Progress observation,
//! process lifecycle through the two-method Adapter trait, and the flat task directory
//! layout.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use myrlet_protocol::ExecutorKind;
use myrlet_protocol::MAX_PROGRESS_FILE_BYTES;
use myrlet_protocol::MAX_RESULT_BYTES;
use myrlet_protocol::{CancelState, TaskDefinition, MAX_PROMPT_BYTES};
use myrlet_protocol::{SlotId, TaskId};
use myrlet_worker::ExecutorAdapter as _;
use myrlet_worker::{
    build_startup_prompt, read_local_progress, read_result, ActivityCheckpoint, ActivityTailer,
    HarnessKind, LocalProgress, LocalResult, LocalTaskRecord, ProcessAdapter, ProgressSnapshot,
    StartupPromptError, SubmitRequest, TaskStore, MAX_STARTUP_PROMPT_BYTES,
};
use tokio::sync::mpsc;

mod support;

fn record(root: &Path, task: &str, slot: &str) -> LocalTaskRecord {
    let dir = root.join(task);
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    LocalTaskRecord::new(
        TaskId::new(task),
        SlotId::new(slot),
        ExecutorKind::Process,
        dir,
    )
}

fn submit_request(task_dir: &Path) -> SubmitRequest {
    submit_request_with(task_dir, "task_01")
}

fn submit_request_with(task_dir: &Path, task_id: &str) -> SubmitRequest {
    let task: TaskDefinition =
        serde_json::from_str(r#"{"title":"Build","prompt":"Run the test suite."}"#).unwrap();
    SubmitRequest {
        task_id: TaskId::new(task_id),
        task,
        task_dir: task_dir.to_path_buf(),
        executor_kind: ExecutorKind::Process,
        startup_prompt: String::new(),
        hub_url: None,
        hub_ca_file: None,
    }
}

#[test]
fn task_store_registration_is_idempotent_durable_and_write_through() {
    let temp = tempfile::tempdir().unwrap();
    let store = TaskStore::open(support::tasks_dir(temp.path())).unwrap();
    let first = record(
        temp.path().join("worker/tasks").as_path(),
        "task_01",
        "slot-1",
    );

    assert!(store.register_if_absent(first.clone()).unwrap());
    assert!(
        !store.register_if_absent(first.clone()).unwrap(),
        "a replayed claim must not re-register"
    );
    assert!(store.get(&TaskId::new("task_01")).is_some());
    assert!(store.get(&TaskId::new("task_missing")).is_none());

    store
        .update(&TaskId::new("task_01"), |record| {
            record.mark_finish_pending();
            record.executor_kind = ExecutorKind::Claude;
        })
        .unwrap();

    // A second store instance sees the same durable state (restart path).
    let reopened = TaskStore::open(support::tasks_dir(temp.path())).unwrap();
    let loaded = reopened.load_all();
    assert_eq!(loaded.len(), 1);
    assert!(loaded[0].finish_pending());
    assert_eq!(loaded[0].executor_kind, ExecutorKind::Claude);

    // The record lives at `worker/tasks/<taskId>/task.json`, mode `0600`.
    let path = temp.path().join("worker/tasks/task_01/task.json");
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
    let store = TaskStore::open(support::tasks_dir(temp.path())).unwrap();
    store
        .register_if_absent(record(&root, "task_01", "slot-1"))
        .unwrap();
    let record_path = root.join("task_01/task.json");
    let before = std::fs::read(&record_path).unwrap();

    // A non-empty directory at the destination makes the atomic `rename` fail for real.
    std::fs::remove_file(&record_path).unwrap();
    std::fs::create_dir(&record_path).unwrap();
    let result = store.update(&TaskId::new("task_01"), |record| {
        record.mark_finish_pending();
        record.progress_acked_sha256 = Some("deadbeef".to_owned());
    });
    assert!(result.is_err(), "a failed write is reported, not ignored");
    let unchanged = store.get(&TaskId::new("task_01")).unwrap();
    assert!(
        !unchanged.finish_pending(),
        "memory never claims state that was not durably written"
    );
    assert_eq!(unchanged.progress_acked_sha256, None);

    // Restoring the path (private mode included) lets the same update succeed.
    std::fs::remove_dir(&record_path).unwrap();
    myrlet_protocol::write_private_file_atomic(&record_path, &before).unwrap();
    store
        .update(&TaskId::new("task_01"), |record| {
            record.progress_acked_sha256 = Some("cafebabe".to_owned())
        })
        .unwrap()
        .expect("registered Task");
    assert_eq!(
        store
            .get(&TaskId::new("task_01"))
            .unwrap()
            .progress_acked_sha256
            .as_deref(),
        Some("cafebabe")
    );
}

#[test]
fn a_no_op_update_does_not_rewrite_task_json() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("worker/tasks").to_path_buf();
    let store = TaskStore::open(support::tasks_dir(temp.path())).unwrap();
    store
        .register_if_absent(record(&root, "task_01", "slot-1"))
        .unwrap();
    let record_path = root.join("task_01/task.json");
    let before = std::fs::read(&record_path).unwrap();
    // An atomic write replaces the file, so even a rewrite with identical bytes gets a new
    // inode on Unix. It is the strongest cheap signal that no write happened at all.
    #[cfg(unix)]
    let before_ino = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(&record_path).unwrap().ino()
    };

    let unchanged = store
        .update(&TaskId::new("task_01"), |_record| {})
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
    let store = TaskStore::open(support::tasks_dir(temp.path())).unwrap();
    store
        .register_if_absent(record(
            temp.path().join("worker/tasks").as_path(),
            "task_01",
            "slot-1",
        ))
        .unwrap();
    assert_eq!(store.occupied_slots(), vec![SlotId::new("slot-1")]);

    // A local observation that the group is gone frees the Slot before any Finish ack.
    store
        .update(&TaskId::new("task_01"), |record| {
            record.group_observed_gone = true
        })
        .unwrap();
    assert!(
        store.occupied_slots().is_empty(),
        "a gone group frees the Slot"
    );

    // An unacknowledged Finish alone does not free it.
    store
        .update(&TaskId::new("task_01"), |record| {
            record.group_observed_gone = false;
            record.mark_finish_pending();
        })
        .unwrap();
    assert_eq!(store.occupied_slots(), vec![SlotId::new("slot-1")]);
    store
        .update(&TaskId::new("task_01"), |record| record.mark_finish_acked())
        .unwrap();
    assert!(
        store.occupied_slots().is_empty(),
        "an acked Finish frees the Slot"
    );
}

#[test]
fn progress_watch_validates_normalizes_and_never_creates_the_file() {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("tasks");
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("progress.json");
    // A Harness writes its own private file; the test does the same rather than widening it.
    let write = |bytes: &[u8]| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&path)
            .unwrap();
        file.write_all(bytes).unwrap();
    };

    assert_eq!(
        read_local_progress(&path),
        LocalProgress::Absent,
        "a missing file is not Progress"
    );
    assert!(
        !path.exists(),
        "the Worker must never create the Progress file"
    );

    write(b"{\"progress\":[{\"index\":1,");
    assert!(
        matches!(read_local_progress(&path), LocalProgress::Invalid(_)),
        "partial JSON is invalid, never relayed"
    );

    write(br#"{"progress":[{"index":1,"title":"starting","status":"running","estimateMin":5}]}"#);
    let first = match read_local_progress(&path) {
        LocalProgress::Report(snapshot) => snapshot,
        other => panic!("a valid report reads: {other:?}"),
    };
    assert_eq!(first.sha256.len(), 64);
    assert_eq!(first.sha256, myrlet_protocol::sha256_hex(&first.canonical));
    assert_eq!(first.document.progress[0].estimate_min, 5);

    // Formatting, member order, and unknown fields never change the digest.
    write(
        br#"{"unknown":true,"estimatedRemainingMs":0,"progress":[{"status":"running","title":"starting","index":1,"estimateMin":5,"extra":null}]}"#,
    );
    let same = match read_local_progress(&path) {
        LocalProgress::Report(snapshot) => snapshot,
        other => panic!("a valid report reads: {other:?}"),
    };
    assert_eq!(same.sha256, first.sha256, "the normalized digest is stable");

    write(br#"{"progress":[{"index":2,"title":"later","status":"pending","estimateMin":1}]}"#);
    let changed = match read_local_progress(&path) {
        LocalProgress::Report(snapshot) => snapshot,
        other => panic!("a valid report reads: {other:?}"),
    };
    assert_ne!(changed.sha256, first.sha256, "different content changes it");

    // Oversized input is refused, never partially relayed.
    let oversized = vec![b'x'; MAX_PROGRESS_FILE_BYTES + 1];
    write(&oversized);
    assert!(matches!(
        read_local_progress(&path),
        LocalProgress::Invalid(_)
    ));
}

#[cfg(unix)]
#[test]
fn progress_watch_refuses_symlinks_and_wide_modes() {
    use std::os::unix::fs::PermissionsExt;
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("tasks");
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("progress.json");
    std::fs::write(&path, br#"{"progress":[]}"#).unwrap();

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        matches!(read_local_progress(&path), LocalProgress::Invalid(_)),
        "a group/world-readable file is refused, not cleared"
    );

    let replacement = dir.join("replacement.json");
    myrlet_protocol::write_private_file_atomic(&replacement, br#"{"progress":[]}"#).unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    assert!(matches!(
        read_local_progress(&path),
        LocalProgress::Report(_)
    ));
    std::fs::write(&replacement, br#"{"progress":[]}"#).unwrap();
    std::fs::set_permissions(&replacement, std::fs::Permissions::from_mode(0o644)).unwrap();
    std::fs::rename(&replacement, &path).unwrap();
    assert!(matches!(
        read_local_progress(&path),
        LocalProgress::Invalid(_)
    ));
    let target = temp.path().join("elsewhere.json");
    std::fs::write(&target, br#"{"progress":[]}"#).unwrap();
    std::fs::remove_file(&path).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(
        matches!(read_local_progress(&path), LocalProgress::Invalid(_)),
        "a symlinked Progress file is never read"
    );
}

#[test]
fn result_read_is_bounded_utf8_and_never_creates_the_file() {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("tasks");
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("result.md");

    assert_eq!(
        read_result(&path),
        LocalResult::Absent,
        "missing output is not a result"
    );
    assert!(
        !path.exists(),
        "the Worker must never create the result file"
    );

    myrlet_protocol::write_private_file_atomic(&path, b"   \n").unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Empty,
        "blank output is no result"
    );

    myrlet_protocol::write_private_file_atomic(&path, b"# Findings\n\n- one\n").unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Content("# Findings\n\n- one\n".to_string())
    );

    #[cfg(unix)]
    {
        use std::os::unix::fs::{symlink, PermissionsExt};
        let link = dir.join("linked.md");
        symlink(&path, &link).unwrap();
        assert_eq!(
            read_result(&link),
            LocalResult::Unreadable,
            "a symlink is never a result"
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            read_result(&path),
            LocalResult::Unreadable,
            "a group-readable file is unsafe"
        );
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }
    myrlet_protocol::write_private_file_atomic(&path, &[0xff, 0xfe]).unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Unreadable,
        "invalid UTF-8 is unsafe"
    );

    let oversized = vec![b'x'; MAX_RESULT_BYTES + 1];
    myrlet_protocol::write_private_file_atomic(&path, &oversized).unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Unreadable,
        "oversized is unsafe"
    );
}

#[test]
fn a_missing_task_directory_is_not_reported_as_an_absent_file() {
    let temp = tempfile::tempdir().unwrap();
    let missing = temp.path().join("tasks").join("task_missing");

    assert!(
        matches!(
            read_local_progress(&missing.join("progress.json")),
            LocalProgress::Invalid(_)
        ),
        "a missing Task directory is invalid, not absent Progress"
    );
    assert_eq!(
        read_result(&missing.join("result.md")),
        LocalResult::Unreadable,
        "a missing Task directory is unreadable, not an absent Result"
    );
}

/// A file that grows while it is being read is still being written, so its current text is
/// a prefix and must never be relayed. A writer appends steadily across many reads; each
/// read that catches an append mid-flight must be `Unreadable`, and once the writer stops
/// the complete text is relayed. A single snapshot taken mid-write would return the prefix
/// as `Content`, which the old implementation did.
#[test]
fn result_read_refuses_a_file_still_being_written() {
    use std::io::Write;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("results");
    myrlet_protocol::ensure_private_dir(&dir).unwrap();
    let path = dir.join("delivery_01.md");

    // A settled file is relayed immediately and in full.
    myrlet_protocol::write_private_file_atomic(&path, b"# Findings\n\n- one\n").unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Content("# Findings\n\n- one\n".to_string()),
        "a quiet file is a complete Result"
    );

    // Keep appending in another thread so a read is very likely to span an append. The
    // check is probabilistic by nature (it depends on a write landing inside one read), so
    // write steadily for the whole sampling window and require every read to be either the
    // full text or `Unreadable` -- never a partial prefix. Appends are paced and capped
    // below the 64 KiB Result cap so the file is still growing while the reads run and the
    // settled file is a legitimate Result rather than an oversized `Unreadable` (which
    // would make the final assertion vacuous).
    let cap = myrlet_protocol::MAX_RESULT_BYTES / 2;
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let path = path.clone();
        let stop = Arc::clone(&stop);
        std::thread::spawn(move || {
            let mut file = std::fs::OpenOptions::new()
                .append(true)
                .open(&path)
                .unwrap();
            let mut written = 0;
            while !stop.load(Ordering::Relaxed) && written + 7 <= cap {
                file.write_all(b"- more\n").unwrap();
                written += 7;
                // Pace the writer so its growth outlives the read loop below instead of
                // finishing in a few milliseconds before the first read samples it.
                std::thread::sleep(std::time::Duration::from_micros(50));
            }
        })
    };

    let mut saw_unreadable = false;
    for _ in 0..200 {
        match read_result(&path) {
            LocalResult::Unreadable => saw_unreadable = true,
            // A fully settled read is impossible while the size keeps changing, but a read
            // that lands between two appends may legitimately observe and return the whole
            // current text; it must be the complete current file, never a torn prefix.
            LocalResult::Content(text) => {
                let on_disk = std::fs::read_to_string(&path).unwrap();
                assert!(
                    on_disk.starts_with(&text),
                    "a relayed Result must be a whole-file snapshot, not a torn prefix"
                );
            }
            other => panic!("a growing file is never Absent/Empty: {other:?}"),
        }
    }
    stop.store(true, Ordering::Relaxed);
    writer.join().unwrap();
    assert!(
        saw_unreadable,
        "a steadily growing file must be classified Unreadable during a write"
    );

    // Once the writer has stopped, the complete text is relayed.
    let settled = std::fs::read_to_string(&path).unwrap();
    assert_eq!(
        read_result(&path),
        LocalResult::Content(settled),
        "the settled file relays its complete text"
    );
}

#[test]
fn an_observed_step_end_never_precedes_its_reported_start() {
    let document = myrlet_protocol::ProgressFileDocument::parse_bounded(
        br#"{"progress":[{"index":1,"title":"t","status":"done","estimateMin":1,"startedAtMs":5000}]}"#,
    )
    .unwrap();
    let mut ends = BTreeMap::new();

    let too_early = ProgressSnapshot::of(&document)
        .unwrap()
        .observe_ends(Some(4_000), &mut ends)
        .unwrap();
    assert_eq!(
        too_early.document.progress[0].ended_at_ms, None,
        "an actual end before the actual start is omitted, never rewritten"
    );
    assert!(ends.is_empty());

    let observed = ProgressSnapshot::of(&document)
        .unwrap()
        .observe_ends(Some(6_000), &mut ends)
        .unwrap();
    assert_eq!(observed.document.progress[0].ended_at_ms, Some(6_000));
    assert_eq!(ends.get(&1), Some(&6_000));
}

#[test]
fn startup_prompt_names_the_task_directory_and_the_done_command() {
    let task_dir = Path::new("/var/lib/myrlet/worker/tasks/task_01");
    let prompt = build_startup_prompt(&submit_request(task_dir)).expect("startup prompt");
    assert!(prompt.contains("Task ID: task_01"));
    assert!(prompt.contains("/var/lib/myrlet/worker/tasks/task_01"));
    assert!(prompt.contains("/var/lib/myrlet/worker/tasks/task_01/progress.json"));
    assert!(prompt.contains("/var/lib/myrlet/worker/tasks/task_01/result.md"));
    assert!(prompt.contains("myrlet done task_01"));
    assert!(prompt.contains("Run the test suite."));
    // The Progress portion is self-contained and names both the file and the sync command.
    assert!(prompt.contains("Progress file: /var/lib/myrlet/worker/tasks/task_01/progress.json\n"));
    assert!(prompt.contains("myrlet progress sync task_01"));
    assert!(prompt.contains("estimateMin"));
    assert!(!prompt.contains("estimatedRemainingMs"));
    assert!(!prompt.contains("estimatedEndAtMs"));
    assert!(prompt.contains("skipped"));
    assert!(prompt.contains(r#"{"progress":[]}"#));
    for forbidden in [
        "--mcp",
        "CLAUDE.md",
        ".mcp.json",
        "MYRLET_",
        "hook",
        "plugin",
    ] {
        assert!(
            !prompt.contains(forbidden),
            "prompt must not inject {forbidden}"
        );
    }
}

#[test]
fn startup_prompt_progress_section_matches_the_contract_verbatim() {
    let task_dir = Path::new("/var/lib/myrlet/worker/tasks/task_01");
    let prompt = build_startup_prompt(&submit_request(task_dir)).expect("startup prompt");
    let docs = include_str!("../../../docs/architecture/harness-integration.md");
    let heading = docs
        .find("The following is the required content of the Progress portion")
        .expect("the contract names the required Progress text");
    let block_start = heading
        + docs[heading..]
            .find("```text\n")
            .expect("the required Progress text is fenced")
        + "```text\n".len();
    let block_end = block_start
        + docs[block_start..]
            .find("\n```")
            .expect("the required Progress text is fenced");
    let required = docs[block_start..block_end]
        .replace(
            "<progress-path>",
            "/var/lib/myrlet/worker/tasks/task_01/progress.json",
        )
        .replace("<task-id>", "task_01");

    let actual = &prompt[prompt
        .find("You may report Progress")
        .expect("progress section")..][..required.len()];
    let mismatch = required
        .bytes()
        .zip(actual.bytes())
        .position(|(expected, got)| expected != got);
    assert_eq!(
        actual,
        required,
        "the Progress portion must match the contract byte for byte; first mismatch at {mismatch:?}: required={:?} actual={:?}",
        mismatch.and_then(|index| required.get(index..).map(|tail| &tail[..tail.len().min(40)])),
        mismatch.and_then(|index| actual.get(index..).map(|tail| &tail[..tail.len().min(40)]))
    );
    assert!(
        prompt.contains("The Progress file is limited to 64 KiB and the compact report to 16 KiB."),
        "the size limits stay outside the contract paragraph"
    );
}

#[test]
fn startup_prompt_directs_the_harness_to_read_claim_captured_prompts() {
    let dir = Path::new("/tmp/task");
    let prompt = build_startup_prompt(&submit_request(dir)).expect("startup prompt");
    let context = prompt
        .find("myrlet --json context show task_01")
        .expect("claim-scoped context command");
    let task = prompt
        .find("\nTask prompt:\nRun the test suite.")
        .expect("verbatim Task prompt section");
    assert!(context < task, "read instructions precede the Task prompt");
    for command in [
        "myrlet --json context prompts read task_01",
        "myrlet --json context skills read task_01 <name> [path]",
    ] {
        assert!(
            prompt.contains(command),
            "missing context command {command}"
        );
    }
    assert!(!prompt.contains("Prompt body:"));
    assert!(
        prompt.ends_with("Task prompt:\nRun the test suite."),
        "the original Task prompt stays verbatim and last"
    );
}

#[test]
fn startup_prompt_keeps_the_largest_task_prompt_below_the_argv_bound() {
    let dir = Path::new("/tmp/task");
    let mut req = submit_request(dir);
    req.task.prompt = "x".repeat(MAX_PROMPT_BYTES);
    let prompt = build_startup_prompt(&req).expect("the maximum valid Task prompt");
    assert!(prompt.len() <= MAX_STARTUP_PROMPT_BYTES);

    let mut pathological = submit_request(dir);
    pathological.task_dir = PathBuf::from("x".repeat(MAX_STARTUP_PROMPT_BYTES));
    assert!(matches!(
        build_startup_prompt(&pathological),
        Err(StartupPromptError::TooLong { .. })
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn a_term_immune_group_is_killed_and_then_confirmed() {
    let temp = tempfile::tempdir().unwrap();
    let ready = temp.path().join("ready");
    let script = format!(
        "trap '' TERM; : > {}; while :; do sleep 0.05; done",
        ready.display()
    );
    let adapter = ProcessAdapter::new(
        Some(PathBuf::from("/bin/sh")),
        vec!["-c".to_owned(), script],
    );
    let (on_exit, mut exited) = mpsc::channel(myrlet_worker::EXIT_CHANNEL_CAPACITY);
    let execution_ref = adapter
        .submit(submit_request(temp.path()), on_exit)
        .await
        .unwrap();
    poll_ready(&ready);

    assert_eq!(adapter.cancel(&execution_ref).await, CancelState::Confirmed);
    exited.recv().await.expect("handling must end");

    // The captured stdout/stderr are files in the Task directory, not pipes.
    assert!(temp.path().join("events.jsonl").exists());
    assert!(temp.path().join("stderr.log").exists());
}

#[cfg(unix)]
#[tokio::test]
async fn the_process_executor_reports_end_of_handling_and_confirms_cancel() {
    let temp = tempfile::tempdir().unwrap();
    let adapter = ProcessAdapter::new(
        Some(PathBuf::from("/bin/sh")),
        vec!["-c".to_owned(), "sleep 30".to_owned()],
    );
    let (on_exit, mut exited) = mpsc::channel(myrlet_worker::EXIT_CHANNEL_CAPACITY);
    let execution_ref = adapter
        .submit(submit_request(temp.path()), on_exit)
        .await
        .unwrap();

    assert_eq!(adapter.cancel(&execution_ref).await, CancelState::Confirmed);
    let ended = exited
        .recv()
        .await
        .expect("end of handling must be reported");
    assert_eq!(
        ended,
        myrlet_worker::HandlingEnded {
            task_id: TaskId::new("task_01"),
            execution_ref: execution_ref.clone(),
        }
    );
    assert_eq!(adapter.cancel(&execution_ref).await, CancelState::Confirmed);
}

#[cfg(unix)]
#[tokio::test]
async fn a_natural_exit_reports_handling_once() {
    let temp = tempfile::tempdir().unwrap();
    let adapter = ProcessAdapter::new(
        Some(PathBuf::from("/bin/sh")),
        vec!["-c".to_owned(), "exit 3".to_owned()],
    );
    let (on_exit, mut exited) = mpsc::channel(myrlet_worker::EXIT_CHANNEL_CAPACITY);
    adapter
        .submit(submit_request(temp.path()), on_exit)
        .await
        .unwrap();

    let ended = tokio::time::timeout(Duration::from_secs(10), exited.recv())
        .await
        .unwrap()
        .expect("end of handling must be reported");
    assert_eq!(ended.task_id, TaskId::new("task_01"));
    assert!(
        exited.try_recv().is_err(),
        "end of handling is reported once"
    );
}

/// A stalled exit consumer only delays end-of-handling events; it never drops them. Both
/// children exit while the consumer is not reading, the single-capacity channel holds exactly
/// one event, and the second producer stays parked until the consumer resumes.
#[cfg(unix)]
#[tokio::test]
async fn a_stalled_consumer_preserves_every_end_event_under_backpressure() {
    let first = tempfile::tempdir().unwrap();
    let second = tempfile::tempdir().unwrap();
    let first_ready = first.path().join("ready");
    let second_ready = second.path().join("ready");
    // A channel deliberately smaller than the number of exits proves producers wait for
    // capacity instead of dropping.
    let (on_exit, mut exited) = mpsc::channel(1);
    let first_adapter = ProcessAdapter::new(
        Some(PathBuf::from("/bin/sh")),
        vec![
            "-c".to_owned(),
            format!("touch {}; exit 0", first_ready.display()),
        ],
    );
    let second_adapter = ProcessAdapter::new(
        Some(PathBuf::from("/bin/sh")),
        vec![
            "-c".to_owned(),
            format!("touch {}; exit 0", second_ready.display()),
        ],
    );
    let first_ref = first_adapter
        .submit(
            submit_request_with(first.path(), "task_one"),
            on_exit.clone(),
        )
        .await
        .unwrap();
    let second_ref = second_adapter
        .submit(submit_request_with(second.path(), "task_two"), on_exit)
        .await
        .unwrap();
    drop((first_adapter, second_adapter));

    // Wait until both children reached their exit path and the first event filled the
    // channel. Only then does the second producer have to wait for capacity.
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !(first_ready.exists() && second_ready.exists() && exited.len() == 1) {
        assert!(
            std::time::Instant::now() < deadline,
            "both children must exit and fill the single-capacity channel"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // A larger channel would let the second event arrive while no consumer is reading, so
    // the channel must still hold exactly one event after the producers had ample time.
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(
        exited.len(),
        1,
        "the second producer must block instead of enlarging the channel contents"
    );

    let mut seen = Vec::new();
    for _ in 0..2 {
        let ended = tokio::time::timeout(Duration::from_secs(10), exited.recv())
            .await
            .expect("a preserved end event is delivered once the consumer resumes")
            .expect("end of handling must be reported");
        seen.push(ended);
    }
    seen.sort_by(|a, b| a.task_id.as_str().cmp(b.task_id.as_str()));
    assert_eq!(
        seen,
        vec![
            myrlet_worker::HandlingEnded {
                task_id: TaskId::new("task_one"),
                execution_ref: first_ref,
            },
            myrlet_worker::HandlingEnded {
                task_id: TaskId::new("task_two"),
                execution_ref: second_ref,
            },
        ],
        "both end events survive a stalled then resumed consumer"
    );
}

/// Poll until the child script installed its trap and started looping.
#[cfg(unix)]
fn poll_ready(path: &Path) {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if path.exists() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the harness script never became ready");
}

#[test]
fn activity_tailer_resumes_from_a_persisted_offset() {
    let temp = tempfile::tempdir().unwrap();
    let events = temp.path().join("events.jsonl");
    std::fs::write(
        &events,
        "{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"one\"}]},\"parent_tool_use_id\":null}\n",
    )
    .unwrap();
    let mut tailer = ActivityTailer::new(HarnessKind::Claude, ActivityCheckpoint::fresh());
    let first = tailer.poll(&events);
    assert_eq!(first.items.len(), 1);
    let offset = first.offset;

    let checkpoint = ActivityCheckpoint {
        offset,
        next_seq: 2,
        ..ActivityCheckpoint::fresh()
    };
    let mut resumed = ActivityTailer::new(HarnessKind::Claude, checkpoint);
    assert!(
        resumed.poll(&events).items.is_empty(),
        "no re-upload after resume"
    );
}

#[test]
fn startup_prompt_points_at_structured_context_only_when_present() {
    let dir = Path::new("/var/lib/myrlet/worker/tasks/task_01");
    // No structured context: the prompt is unchanged and points nowhere extra.
    let plain = build_startup_prompt(&submit_request(dir)).expect("startup prompt");
    assert!(!plain.contains("structured context"), "{plain}");
    assert!(!plain.contains("myrlet --json tasks show"), "{plain}");

    // A present field is named, never inlined, and the Harness is told where to fetch it
    // through the structured CLI command.
    let mut req = submit_request(dir);
    req.task.input = Some(serde_json::json!({"path": "src/lib.rs", "secret": "do-not-inline"}));
    let prompt = build_startup_prompt(&req).expect("startup prompt");
    assert!(prompt.contains("structured context: input."), "{prompt}");
    assert!(
        prompt.contains("\n  myrlet --json tasks show task_01\n"),
        "the prompt names the exact structured CLI command: {prompt}"
    );
    assert!(
        !prompt.contains("do-not-inline"),
        "structured fields are never inlined into the prompt"
    );

    // Multiple present fields are listed in the fixed order, not the struct's.
    let mut req = submit_request(dir);
    req.task.input = Some(serde_json::json!({}));
    req.task.expected_output = Some(serde_json::json!({"ok": true}));
    req.task.external_references = vec!["https://example.test/spec".into()];
    let prompt = build_startup_prompt(&req).expect("startup prompt");
    assert!(
        prompt.contains("structured context: input, expectedOutput, externalReferences."),
        "{prompt}"
    );
    assert!(
        prompt.contains("\n  myrlet --json tasks show task_01\n"),
        "{prompt}"
    );
    // The Task prompt remains verbatim and last after both context pointers.
    assert!(
        prompt.ends_with("\nTask prompt:\nRun the test suite."),
        "{prompt}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn launched_harness_inherits_live_hub_connection_settings() {
    let temp = tempfile::tempdir().unwrap();
    let ca = temp.path().join("hub-ca.pem");
    let adapter = ProcessAdapter::new(
        Some(PathBuf::from("/bin/sh")),
        vec![
            "-c".to_owned(),
            r#"printf '%s\n%s\n' "$MYRLET_HUB_URL" "$MYRLET_HUB_CA_FILE""#.to_owned(),
        ],
    );
    let mut request = submit_request(temp.path());
    request.hub_url = Some("https://hub.example.invalid:4140".to_owned());
    request.hub_ca_file = Some(ca.clone());
    let (on_exit, mut exited) = mpsc::channel(myrlet_worker::EXIT_CHANNEL_CAPACITY);
    adapter.submit(request, on_exit).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), exited.recv())
        .await
        .unwrap()
        .expect("end of handling");
    let output = std::fs::read_to_string(temp.path().join("events.jsonl")).unwrap();
    assert_eq!(
        output,
        format!("https://hub.example.invalid:4140\n{}\n", ca.display())
    );
}
