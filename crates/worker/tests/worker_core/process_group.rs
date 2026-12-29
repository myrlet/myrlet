//! Process lifecycle through the adapter contract: cancel confirmation and end-of-handling
//! delivery, including backpressure.

use std::path::{Path, PathBuf};
use std::time::Duration;

use execution::ExecutorAdapter as _;
use execution::ProcessAdapter;
use protocol::{CancelState, TaskId};
use tokio::sync::mpsc;

use super::common::{submit_request, submit_request_with};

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
    let (on_exit, mut exited) = mpsc::channel(execution::EXIT_CHANNEL_CAPACITY);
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
    let (on_exit, mut exited) = mpsc::channel(execution::EXIT_CHANNEL_CAPACITY);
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
        execution::HandlingEnded {
            reason: protocol::RoundEndReason::Cancelled,
            exit_success: None,
            task_id: TaskId::new("R1DX502S605EFK24").unwrap(),
            execution_ref: execution_ref.clone(),
            group_gone: true,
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
    let (on_exit, mut exited) = mpsc::channel(execution::EXIT_CHANNEL_CAPACITY);
    adapter
        .submit(submit_request(temp.path()), on_exit)
        .await
        .unwrap();

    let ended = tokio::time::timeout(Duration::from_secs(10), exited.recv())
        .await
        .unwrap()
        .expect("end of handling must be reported");
    assert_eq!(ended.task_id, TaskId::new("R1DX502S605EFK24").unwrap());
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
            submit_request_with(first.path(), "CDD5NYYMD1MVK3KK"),
            on_exit.clone(),
        )
        .await
        .unwrap();
    let second_ref = second_adapter
        .submit(
            submit_request_with(second.path(), "DD6NVAA26AB8R3V1"),
            on_exit,
        )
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
            execution::HandlingEnded {
                reason: protocol::RoundEndReason::Terminated,
                exit_success: Some(true),
                task_id: TaskId::new("CDD5NYYMD1MVK3KK").unwrap(),
                execution_ref: first_ref,
                group_gone: true,
            },
            execution::HandlingEnded {
                reason: protocol::RoundEndReason::Terminated,
                exit_success: Some(true),
                task_id: TaskId::new("DD6NVAA26AB8R3V1").unwrap(),
                execution_ref: second_ref,
                group_gone: true,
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
