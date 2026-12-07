//! Real-binary smoke checks of the native Harness Adapter (ignored by default; they spend
//! model tokens). Run one with, for example:
//!
//! ```text
//! cargo test -p myrlet-worker --test native_smoke_test -- --ignored --nocapture pi
//! ```
//!
//! Each launches the installed Harness from `PATH` in a temporary Task directory, delivers a
//! long-running startup prompt, then pauses, appends a follow-up, resumes, and waits for the
//! settled execution to close.

#![cfg(unix)]

use std::path::Path;
use std::time::{Duration, Instant};

use myrlet_protocol::{
    AppendDelivery, ControlOperation, TaskControlPayload, TaskDefinition, TaskId,
};
use myrlet_worker::{
    ExecutorAdapter, HandlingEnded, HarnessCliAdapter, HarnessKind, NativeSessionStart,
    SubmitRequest,
};
use tokio::sync::mpsc;

mod support;

const PROMPT: &str =
    "Count from 1 to 300, one number per line, with no other text. Do not use any tools.";

fn control(id: &str, operation: ControlOperation, message: Option<&str>) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("task_smoke"),
        request_id: id.to_owned(),
        operation,
        message: message.map(str::to_owned),
        delivery: (operation == ControlOperation::Append).then_some(AppendDelivery::FollowUp),
    }
}

fn events_len(dir: &Path) -> u64 {
    std::fs::metadata(dir.join("events.jsonl")).map_or(0, |meta| meta.len())
}

async fn smoke(kind: HarnessKind) {
    let temp = tempfile::tempdir().unwrap();
    let task_dir = support::tasks_dir(temp.path()).join("task_smoke");
    myrlet_protocol::ensure_private_dir(&task_dir).unwrap();
    let model = std::env::var("MYRLET_SMOKE_MODEL").ok();
    let task: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Smoke",
        "prompt": PROMPT,
        "execution": {"preferredModel": model, "timeoutSeconds": 300},
    }))
    .unwrap();
    let adapter = HarnessCliAdapter::new(kind, None);
    let (on_exit, mut exited) = mpsc::channel::<HandlingEnded>(4);
    let started = Instant::now();
    let execution_ref = adapter
        .submit(
            SubmitRequest {
                task_id: TaskId::new("task_smoke"),
                task,
                task_dir: task_dir.clone(),
                executor_kind: kind.executor_kind(),
                startup_prompt: PROMPT.to_owned(),
                hub_url: None,
                hub_ca_file: None,
                native_session: NativeSessionStart::Fresh,
                previous_task: None,
            },
            on_exit,
        )
        .await
        .expect("submit");
    eprintln!(
        "[{kind:?}] submitted in {:?}: {execution_ref}",
        started.elapsed()
    );

    // Let the turn produce output before pausing it.
    let deadline = Instant::now() + Duration::from_secs(90);
    while events_len(&task_dir) < 4_000 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    eprintln!(
        "[{kind:?}] events before pause: {} bytes",
        events_len(&task_dir)
    );
    let pause = adapter
        .control(
            &execution_ref,
            &control("smoke-pause", ControlOperation::Pause, None),
        )
        .await;
    eprintln!("[{kind:?}] pause: {pause:?}");
    let status = adapter
        .control(
            &execution_ref,
            &control("smoke-status", ControlOperation::Status, None),
        )
        .await;
    eprintln!("[{kind:?}] status: {status:?}");
    let append = adapter
        .control(
            &execution_ref,
            &control(
                "smoke-append",
                ControlOperation::Append,
                Some("Finally reply with only the word DONE."),
            ),
        )
        .await;
    eprintln!("[{kind:?}] append: {append:?}");
    let resume = adapter
        .control(
            &execution_ref,
            &control(
                "smoke-resume",
                ControlOperation::Resume,
                Some("Stop counting. Reply with only the word PONG."),
            ),
        )
        .await;
    eprintln!("[{kind:?}] resume: {resume:?}");

    let end = tokio::time::timeout(Duration::from_secs(240), exited.recv())
        .await
        .expect("handling ends")
        .expect("end event");
    eprintln!(
        "[{kind:?}] HandlingEnded after {:?}: {}",
        started.elapsed(),
        end.execution_ref
    );
    let events = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default();
    let stderr = std::fs::read_to_string(task_dir.join("stderr.log")).unwrap_or_default();
    eprintln!(
        "[{kind:?}] events.jsonl {} bytes, {} records; PONG seen: {}; DONE seen: {}; stderr {} bytes",
        events.len(),
        events.lines().count(),
        events.contains("PONG"),
        events.contains("DONE"),
        stderr.len()
    );
    for line in events
        .lines()
        .rev()
        .take(3)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        eprintln!(
            "[{kind:?}] tail: {}",
            line.chars().take(300).collect::<String>()
        );
    }
    assert_eq!(end.execution_ref, execution_ref);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Pi"]
async fn pi() {
    smoke(HarnessKind::Pi).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Claude Code"]
async fn claude() {
    smoke(HarnessKind::Claude).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Codex"]
async fn codex() {
    smoke(HarnessKind::Codex).await;
}
