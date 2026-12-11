//! Real-binary smoke checks of the native Harness Adapter (ignored by default; they spend
//! model tokens). Run one with, for example:
//!
//! ```text
//! cargo test -p execution --test native_smoke_test -- --ignored --nocapture pi
//! ```
//!
//! Each launches the installed Harness from `PATH` in a temporary Task directory, delivers a
//! long-running startup prompt, appends one follow-up message, and waits for the settled
//! execution to close.
//!
//! The `*_manual_idle` checks exercise manual completion end to end on the real binary: the
//! first turn settles to idle, delayed appends run further turns in the same native Session
//! and process, and an explicit Close ends it. Run one with, for example:
//!
//! ```text
//! MYRLET_REAL_HARNESS=pi cargo test -p execution --test native_smoke_test \
//!   -- --ignored --nocapture pi_manual_idle --test-threads=1
//! ```

#![cfg(unix)]

use std::path::Path;
use std::time::{Duration, Instant};

use execution::{ExecutorAdapter, HandlingEnded, HarnessCliAdapter, HarnessKind, SubmitRequest};
use protocol::{
    AppendDelivery, CompletionPolicy, ControlOperation, ControlOutcome, ExecutionState,
    TaskControlPayload, TaskDefinition, TaskId,
};
use tokio::sync::mpsc;

mod support;

const PROMPT: &str =
    "Count from 1 to 300, one number per line, with no other text. Do not use any tools.";

fn append(id: &str, message: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("32YQH2PWA21JHMMV"),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        delivery: Some(AppendDelivery::FollowUp),
    }
}

fn events_len(dir: &Path) -> u64 {
    std::fs::metadata(dir.join("events.jsonl")).map_or(0, |meta| meta.len())
}

async fn smoke(kind: HarnessKind) {
    let temp = tempfile::tempdir().unwrap();
    let task_dir = support::tasks_dir(temp.path()).join("32YQH2PWA21JHMMV");
    protocol::ensure_private_dir(&task_dir).unwrap();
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
                task_id: TaskId::new("32YQH2PWA21JHMMV"),
                task,
                task_dir: task_dir.clone(),
                executor_kind: kind.executor_kind(),
                startup_prompt: PROMPT.to_owned(),
                hub_url: None,
                hub_ca_file: None,
            },
            on_exit,
        )
        .await
        .expect("submit");
    eprintln!(
        "[{kind:?}] submitted in {:?}: {execution_ref}",
        started.elapsed()
    );

    // Let the turn produce output before appending.
    let deadline = Instant::now() + Duration::from_secs(90);
    while events_len(&task_dir) < 4_000 && Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    eprintln!(
        "[{kind:?}] events before append: {} bytes",
        events_len(&task_dir)
    );
    let append = adapter
        .control(
            &execution_ref,
            &append("smoke-append", "Finally reply with only the word DONE."),
        )
        .await;
    eprintln!("[{kind:?}] append: {append:?}");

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
        "[{kind:?}] events.jsonl {} bytes, {} records; DONE seen: {}; stderr {} bytes",
        events.len(),
        events.lines().count(),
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

fn manual_append(id: &str, message: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("32YQH2PWA21JHMMV"),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        delivery: Some(AppendDelivery::FollowUp),
    }
}

fn close(task_id: &TaskId) -> TaskControlPayload {
    TaskControlPayload {
        task_id: task_id.clone(),
        request_id: "smoke-close".to_owned(),
        operation: ControlOperation::Close,
        message: None,
        delivery: None,
    }
}

/// Wait until the adapter observes the execution as idle, or panic after `limit`.
async fn wait_idle(adapter: &HarnessCliAdapter, what: &str) {
    let deadline = Instant::now() + Duration::from_secs(240);
    loop {
        if adapter
            .execution_states(&|_| false)
            .iter()
            .any(|(_, state)| *state == ExecutionState::Idle)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what} to reach idle"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
}

/// Manual completion on a real Harness: settle, idle, delayed Appends run further turns in
/// the same native Session and process, and only Close ends the execution.
#[allow(clippy::too_many_lines)]
async fn manual_idle(kind: HarnessKind) {
    let temp = tempfile::tempdir().unwrap();
    let task_id = TaskId::new("32YQH2PWA21JHMMV");
    let task_dir = support::tasks_dir(temp.path()).join(task_id.as_str());
    protocol::ensure_private_dir(&task_dir).unwrap();
    let model = std::env::var("MYRLET_SMOKE_MODEL").ok();
    let task: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Manual idle",
        "prompt": "Reply with one short sentence.",
        "execution": { "preferredModel": model, "timeoutSeconds": 900,
                       "completionPolicy": CompletionPolicy::Manual },
    }))
    .unwrap();
    let adapter = HarnessCliAdapter::new(kind, None);
    let (on_exit, mut exited) = mpsc::channel::<HandlingEnded>(4);
    let started = Instant::now();
    // A fixed token lets a later turn prove it read the earlier native conversation.
    let token = "PINEAPPLE42";
    let execution_ref = adapter
        .submit(
            SubmitRequest {
                task_id: task_id.clone(),
                task,
                task_dir: task_dir.clone(),
                executor_kind: kind.executor_kind(),
                startup_prompt: format!(
                    "Remember the token {token}. Reply with one short sentence. Do not use any tools."
                ),
                hub_url: None,
                hub_ca_file: None,
            },
            on_exit,
        )
        .await
        .expect("submit");
    eprintln!("[{kind:?}] manual submit in {:?}", started.elapsed());

    wait_idle(&adapter, "the first turn").await;
    let session = native_session(&task_dir);
    eprintln!(
        "[{kind:?}] first turn idle at {:?}; native session {session:?}",
        started.elapsed()
    );

    // Turn two reads the earlier conversation back: it must return the startup token.
    let reply = adapter
        .control(
            &execution_ref,
            &manual_append("smoke-recall", "Reply with only the token I gave you."),
        )
        .await;
    assert_eq!(
        reply.outcome,
        ControlOutcome::Accepted,
        "{kind:?}: {reply:?}"
    );
    wait_idle(&adapter, "turn two").await;
    let events = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default();
    assert!(
        events.contains(token),
        "{kind:?}: the second turn recalled the earlier native conversation"
    );
    eprintln!("[{kind:?}] turn 2 (recall) idle at {:?}", started.elapsed());

    // A deliberate idle interval: no turn runs and no keepalive work appears.
    let before = events.len();
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(
        std::fs::read_to_string(task_dir.join("events.jsonl"))
            .map(|text| text.len())
            .unwrap_or(before),
        before,
        "{kind:?}: an idle interval starts no new native work"
    );

    // Turn three on the same native Session and process.
    let reply = adapter
        .control(
            &execution_ref,
            &manual_append("smoke-third", "Now say the word THIRD."),
        )
        .await;
    assert_eq!(
        reply.outcome,
        ControlOutcome::Accepted,
        "{kind:?}: {reply:?}"
    );
    wait_idle(&adapter, "turn three").await;
    eprintln!("[{kind:?}] turn 3 idle at {:?}", started.elapsed());

    // Exactly one bootstrap: the startup prompt appears once and the later turns are the
    // only other prompts, all on the same native Session observed earlier.
    assert_eq!(
        native_session(&task_dir),
        session,
        "{kind:?}: the native Session identity is unchanged across all turns"
    );
    assert_eq!(
        executions_settled(&task_dir, kind),
        3,
        "{kind:?}: three distinct native turns settled in one Session"
    );

    // The native process is still the submitted one until Close.
    let closed = adapter.control(&execution_ref, &close(&task_id)).await;
    assert_eq!(
        closed.outcome,
        ControlOutcome::Accepted,
        "{kind:?}: {closed:?}"
    );
    let end = tokio::time::timeout(Duration::from_secs(120), exited.recv())
        .await
        .expect("handling ends after Close")
        .expect("end event");
    assert_eq!(end.execution_ref, execution_ref);
    let events = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default();
    eprintln!(
        "[{kind:?}] closed after {:?}; events.jsonl {} bytes, {} records",
        started.elapsed(),
        events.len(),
        events.lines().count()
    );
}

/// The native Session ID the Activity parser observed from the captured stdout, once known.
///
/// The parser is Harness-specific; probe each kind and take the first that names a Session.
fn native_session(task_dir: &Path) -> Option<String> {
    for kind in [
        execution::HarnessKind::Claude,
        execution::HarnessKind::Codex,
        execution::HarnessKind::Pi,
    ] {
        let mut tailer =
            execution::ActivityTailer::new(kind, execution::ActivityCheckpoint::fresh());
        tailer.poll(&task_dir.join("events.jsonl"));
        if let Some(session) = tailer.facts().session_id.clone() {
            return Some(session);
        }
    }
    None
}

/// Count the native terminal records that settled a turn for `kind`.
fn executions_settled(task_dir: &Path, kind: HarnessKind) -> usize {
    let events = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap_or_default();
    let marker = match kind {
        HarnessKind::Pi => "\"agent_settled\"",
        HarnessKind::Claude => "\"type\":\"result\"",
        HarnessKind::Codex => "\"turn/completed\"",
    };
    events.matches(marker).count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Pi"]
async fn pi_manual_idle() {
    if !selected("pi") {
        return;
    }
    manual_idle(HarnessKind::Pi).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Claude Code"]
async fn claude_manual_idle() {
    if !selected("claude") {
        return;
    }
    manual_idle(HarnessKind::Claude).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "spends model tokens on the installed Codex"]
async fn codex_manual_idle() {
    if !selected("codex") {
        return;
    }
    manual_idle(HarnessKind::Codex).await;
}

/// Whether `kind` is named by `MYRLET_REAL_HARNESS` (all kinds when unset).
fn selected(kind: &str) -> bool {
    std::env::var("MYRLET_REAL_HARNESS")
        .map(|value| value.split(',').any(|name| name.trim() == kind))
        .unwrap_or(true)
}
