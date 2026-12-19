//! Process-group lifecycle: a leader exiting must not be mistaken for the whole group
//! ending. A descendant that inherited the original process group keeps handling alive
//! through a bounded grace, then the runner terminates the remaining group and reports the
//! abnormal end so the Slot is released (issues #72, #466).

#![cfg(unix)]

use std::time::Duration;

use execution::ProcessIdentity;
use execution::{HandlingEnded, ProcessRunner, SpawnSpec, StdinMode};
use protocol::{ExecutionRef, TaskId};
use tokio::sync::mpsc;

mod support;

/// Spawn a leader that immediately exits after starting a descendant, so the descendant
/// survives in the leader's original process group.
fn surviving_child_script() -> &'static std::path::Path {
    // `&` puts the sleep in the same process group; the shell then exits.
    std::path::Path::new("/bin/sh")
}

fn spec<'a>(
    program: &'a std::path::Path,
    args: &'a [String],
    events: &'a std::path::Path,
    stderr: &'a std::path::Path,
) -> SpawnSpec<'a> {
    SpawnSpec {
        program,
        args,
        stdin: StdinMode::Null,
        current_dir: None,
        stdout_path: events,
        stderr_path: stderr,
        timeout: None,
        hub_url: None,
        hub_ca_file: None,
    }
}

fn pgid_of(execution_ref: &ExecutionRef) -> i32 {
    ProcessIdentity::parse(execution_ref.as_str())
        .expect("the spawned execution has a provable identity")
        .pgid
}

/// An abnormal leader exit with a surviving same-group descendant keeps handling open
/// during a bounded grace, then terminates the remaining group, reports the abnormal end
/// with its unsuccessful exit status, and releases the Slot path.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_surviving_same_group_child_is_terminated_after_the_leader_exits() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "sleep 30 & exit 7".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("EYFKX7YHX060SSXW").unwrap(),
            spec(
                surviving_child_script(),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .expect("spawn the leader")
        .execution_ref;
    let pgid = pgid_of(&execution_ref);

    // The leader exits almost immediately; the descendant keeps the group alive. During the
    // bounded grace no end is reported yet and the group remains alive.
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(
        rx.try_recv().is_err(),
        "no end of handling may be reported during the orphan grace while a descendant lives"
    );
    assert!(
        execution::group_alive(Some(pgid as u32)),
        "the original process group is still alive during the grace"
    );

    // The bounded grace expires and the runner terminates the remaining group itself.
    let ended = tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .expect("end of handling is reported after the bounded orphan grace")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.task_id, TaskId::new("EYFKX7YHX060SSXW").unwrap());
    assert_eq!(ended.execution_ref, execution_ref);
    assert_eq!(
        ended.reason,
        protocol::RoundEndReason::Terminated,
        "an orphaned descendant is an abnormal termination, never a clean end"
    );
    assert_eq!(
        ended.exit_success,
        Some(false),
        "the abnormal exit status drives failed/terminated convergence"
    );
    assert!(
        !execution::group_alive(Some(pgid as u32)),
        "the remaining process group is gone before handling is reported ended"
    );
}

/// Harness children inherit the same umask as ordinary children of the Worker.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_spawned_child_inherits_the_operator_umask() {
    let ordinary = std::process::Command::new("/bin/sh")
        .args(["-c", "umask"])
        .output()
        .expect("read inherited umask");
    assert!(ordinary.status.success());
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "umask".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    runner
        .spawn(
            "process",
            &TaskId::new("ZBKP02NAK54Q74P0").unwrap(),
            spec(
                std::path::Path::new("/bin/sh"),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .expect("spawn the leader");

    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("end of handling is reported")
        .expect("end-of-handling channel stays open");
    let printed = std::fs::read_to_string(&events).expect("read captured stdout");
    let expected = String::from_utf8(ordinary.stdout).expect("ordinary umask");
    assert_eq!(printed.trim(), expected.trim(), "child umask is inherited");
}

/// The ordinary path is unchanged: with no descendant, the leader exit is the group ending.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_leader_exit_with_no_descendants_reports_handling_ended() {
    let directory = tempfile::tempdir().expect("temp dir");
    let events = directory.path().join("events.jsonl");
    let stderr = directory.path().join("stderr.log");
    let args = vec!["-c".to_owned(), "exit 0".to_owned()];

    let (tx, mut rx) = mpsc::channel::<HandlingEnded>(4);
    let runner = ProcessRunner::new();
    let execution_ref = runner
        .spawn(
            "process",
            &TaskId::new("6PYD3JYR7KJHVVMM").unwrap(),
            spec(
                std::path::Path::new("/bin/sh"),
                &args,
                events.as_path(),
                stderr.as_path(),
            ),
            tx,
        )
        .expect("spawn the leader")
        .execution_ref;

    let ended = tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("end of handling is reported")
        .expect("end-of-handling channel stays open");
    assert_eq!(ended.execution_ref, execution_ref);
}
