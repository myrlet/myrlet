//! The generic ACP Harness Adapter against a deterministic local Rust mock ACP stdio server.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use execution::{
    ActivityParser, AdapterError, ExecutorAdapter, HandlingEnded, HarnessCliAdapter, HarnessKind,
    SubmitRequest,
};
use protocol::{
    CancelState, ControlOperation, ControlOutcome, ControlReason, ExecutionRef, LifecycleEvent,
    RoundEndReason, TaskControlPayload, TaskDefinition, TaskId,
};
use serde_json::Value;
use tokio::sync::mpsc;

mod support;

const FIXTURE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/acp/mock_acp.rs"
);

struct Fixture {
    _temp: tempfile::TempDir,
    task_dir: PathBuf,
    adapter: HarnessCliAdapter,
    exited: mpsc::Receiver<HandlingEnded>,
    idle: tokio::sync::watch::Receiver<u32>,
    lifecycle: Arc<Mutex<Vec<LifecycleEvent>>>,
}

fn mock_program() -> Option<&'static PathBuf> {
    static PROGRAM: OnceLock<Option<PathBuf>> = OnceLock::new();
    PROGRAM
        .get_or_init(|| {
            let rustc = std::env::var_os("RUSTC").map(PathBuf::from).or_else(|| {
                std::env::var_os("PATH")?
                    .to_str()?
                    .split(':')
                    .map(|dir| Path::new(dir).join("rustc"))
                    .find(|path| path.is_file())
            })?;
            let root = std::env::var_os("CARGO_TARGET_TMPDIR")
                .map(PathBuf::from)
                .unwrap_or_else(std::env::temp_dir);
            std::fs::create_dir_all(&root).ok()?;
            let program = root.join(format!("mock-acp-{}", std::process::id()));
            let output = Command::new(rustc)
                .args(["--edition", "2021", "-O", FIXTURE, "-o"])
                .arg(&program)
                .output()
                .ok()?;
            if !output.status.success() {
                eprintln!(
                    "mock ACP helper failed to compile: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                return None;
            }
            Some(program)
        })
        .as_ref()
}

fn request(
    task_dir: &Path,
    prompt: &str,
    policy: protocol::CompletionPolicy,
    lifecycle: execution::LifecycleSender,
) -> SubmitRequest {
    let task: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "ACP",
        "prompt": "unused",
        "execution": {"preferredModel": "model-x", "completionPolicy": policy},
    }))
    .unwrap();
    SubmitRequest {
        task_id: TaskId::new("N4B7A84A56W85H5E").unwrap(),
        task,
        task_dir: task_dir.to_path_buf(),
        startup_prompt: prompt.to_owned(),
        hub_url: None,
        hub_ca_file: None,
        lifecycle,
        activity_boundaries: None,
    }
}

async fn launch(
    prompt: &str,
    policy: protocol::CompletionPolicy,
) -> Option<(Fixture, Result<ExecutionRef, AdapterError>)> {
    launch_with_args(
        prompt,
        policy,
        vec!["--profile".to_owned(), "acp".to_owned()],
    )
    .await
}

async fn launch_with_args(
    prompt: &str,
    policy: protocol::CompletionPolicy,
    args: Vec<String>,
) -> Option<(Fixture, Result<ExecutionRef, AdapterError>)> {
    let temp = tempfile::tempdir().unwrap();
    let Some(program) = mock_program().cloned() else {
        eprintln!("rustc is not available; skipping the ACP native protocol test");
        return None;
    };
    let task_dir = support::tasks_dir(temp.path()).join("N4B7A84A56W85H5E");
    protocol::ensure_private_dir(&task_dir).unwrap();
    let adapter = HarnessCliAdapter::with_args(HarnessKind::Acp, Some(program), args);
    let (on_exit, exited) = mpsc::channel(4);
    let (lifecycle_tx, mut events) = mpsc::unbounded_channel::<execution::RoundSignal>();
    let (idle_tx, idle) = tokio::sync::watch::channel(0);
    let lifecycle = Arc::new(Mutex::new(Vec::new()));
    let lifecycle_for_task = Arc::clone(&lifecycle);
    tokio::spawn(async move {
        while let Some(signal) = events.recv().await {
            lifecycle_for_task
                .lock()
                .unwrap()
                .push(signal.event.clone());
            if let LifecycleEvent::Settle {
                round_number,
                reason: RoundEndReason::Idle,
            } = &signal.event
            {
                idle_tx.send_replace(*round_number);
            }
            let _ = signal.persisted.send(());
        }
    });
    let submitted = adapter
        .submit(request(&task_dir, prompt, policy, lifecycle_tx), on_exit)
        .await;
    let fixture = Fixture {
        _temp: temp,
        task_dir,
        adapter,
        exited,
        idle,
        lifecycle,
    };
    Some((fixture, submitted))
}

fn append(id: &str, message: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("N4B7A84A56W85H5E").unwrap(),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        after_round: None,
    }
}

fn interrupt(id: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("N4B7A84A56W85H5E").unwrap(),
        request_id: id.to_owned(),
        operation: ControlOperation::Interrupt,
        message: None,
        after_round: None,
    }
}

fn close(id: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("N4B7A84A56W85H5E").unwrap(),
        request_id: id.to_owned(),
        operation: ControlOperation::Close,
        message: None,
        after_round: None,
    }
}

fn stdin_records(task_dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(task_dir.join("stdin.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn methods(task_dir: &Path) -> Vec<String> {
    stdin_records(task_dir)
        .into_iter()
        .filter_map(|record| record["method"].as_str().map(str::to_owned))
        .collect()
}

async fn wait_for(what: &str, mut ready: impl FnMut() -> bool) {
    for _ in 0..500 {
        if ready() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("timed out waiting for {what}");
}

async fn ended(fixture: &mut Fixture) -> HandlingEnded {
    tokio::time::timeout(Duration::from_secs(20), fixture.exited.recv())
        .await
        .expect("handling ends")
        .expect("end event")
}

async fn wait_idle(fixture: &mut Fixture, round: u32) {
    tokio::time::timeout(
        Duration::from_secs(10),
        fixture.idle.wait_for(|r| *r == round),
    )
    .await
    .expect("idle boundary")
    .unwrap();
}

async fn wait_settled(fixture: &mut Fixture, round: u32, reason: RoundEndReason) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if fixture.lifecycle.lock().unwrap().iter().any(|event| {
            matches!(
                event,
                LifecycleEvent::Settle {
                    round_number,
                    reason: settled,
                    ..
                } if *round_number == round && *settled == reason
            )
        }) {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for Round {round} to settle as {reason:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

async fn wait_rejected(fixture: &mut Fixture) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    loop {
        if fixture
            .lifecycle
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(event, LifecycleEvent::Rejected { .. }))
        {
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for a Rejected lifecycle event"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn parse_activity(task_dir: &Path) -> (Vec<protocol::ActivityData>, execution::RunFacts) {
    let mut parser = ActivityParser::new(HarnessKind::Acp);
    let raw = std::fs::read_to_string(task_dir.join("events.jsonl")).unwrap();
    let mut events = Vec::new();
    for line in raw.lines() {
        events.extend(parser.push_line(line));
    }
    parser.finish();
    let mut keyed = std::collections::BTreeMap::new();
    let mut keyless = Vec::new();
    for event in events {
        if let Some(key) = event.key {
            keyed.insert(key, event.data);
        } else {
            keyless.push(event.data);
        }
    }
    let mut data: Vec<_> = keyless;
    data.extend(keyed.into_values());
    (data, parser.facts().clone())
}

fn message_texts(data: &[protocol::ActivityData]) -> Vec<String> {
    data.iter()
        .filter_map(|data| match data {
            protocol::ActivityData::Message(message) => Some(message.text.clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_initializes_opens_a_session_streams_activity_and_settles() {
    let Some((mut fixture, submitted)) = launch("say PONG", protocol::CompletionPolicy::Auto).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let end = ended(&mut fixture).await;
    assert_eq!(end.execution_ref, execution_ref);

    let argv: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(fixture.task_dir.join("argv.json")).unwrap())
            .unwrap();
    assert_eq!(argv, ["--profile", "acp"]);
    let cwd = std::fs::read_to_string(fixture.task_dir.join("cwd.txt")).unwrap();
    assert_eq!(
        std::fs::canonicalize(cwd).unwrap(),
        std::fs::canonicalize(&fixture.task_dir).unwrap()
    );
    assert_eq!(
        methods(&fixture.task_dir),
        [
            "initialize",
            "session/new",
            "session/set_model",
            "session/prompt"
        ]
    );
    let records = stdin_records(&fixture.task_dir);
    assert_eq!(records[0]["jsonrpc"], "2.0");
    assert_eq!(records[1]["params"]["mcpServers"], serde_json::json!([]));
    assert_eq!(records[2]["params"]["sessionId"], "mock-session-1");
    assert_eq!(records[2]["params"]["modelId"], "model-x");
    assert_eq!(records[3]["params"]["sessionId"], "mock-session-1");
    assert_eq!(records[3]["params"]["prompt"][0]["type"], "text");
    assert_eq!(records[3]["params"]["prompt"][0]["text"], "say PONG");
    assert_eq!(
        std::fs::read(fixture.task_dir.join("events.jsonl")).unwrap(),
        std::fs::read(fixture.task_dir.join("stdout.copy")).unwrap(),
        "events.jsonl holds the exact stdout bytes and nothing else"
    );

    let mut parser = ActivityParser::new(HarnessKind::Acp);
    let raw = std::fs::read_to_string(fixture.task_dir.join("events.jsonl")).unwrap();
    let mut events = Vec::new();
    for line in raw.lines() {
        events.extend(parser.push_line(line));
    }
    parser.finish();
    let mut messages = std::collections::BTreeMap::new();
    for event in &events {
        if let protocol::ActivityData::Message(data) = &event.data {
            messages.insert(event.key.clone().unwrap_or_default(), data.text.clone());
        }
    }
    assert_eq!(
        messages.values().map(String::as_str).collect::<Vec<_>>(),
        ["Hello world", "DONE"]
    );
    let tool = events
        .iter()
        .filter_map(|event| match &event.data {
            protocol::ActivityData::ToolCall(data) => Some(data),
            _ => None,
        })
        .next_back()
        .expect("tool call");
    assert_eq!(tool.name, "Bash");
    assert_eq!(tool.input, Some(serde_json::json!({"command": "echo hi"})));
    assert_eq!(tool.output.as_deref(), Some("hi\n"));
    assert_eq!(tool.status, protocol::ActivityStatus::Completed);
    assert_eq!(parser.facts().session_id.as_deref(), Some("mock-session-1"));
    assert_eq!(parser.facts().model.as_deref(), Some("model-x"));
    assert_eq!(
        parser.facts().end_outcome,
        Some(protocol::RunEndOutcome::Completed)
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_idle_append_loads_the_saved_session_then_closes() {
    let Some((mut fixture, submitted)) =
        launch("first turn", protocol::CompletionPolicy::Manual).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    wait_idle(&mut fixture, 1).await;
    let mut request = append("idle-1", "second turn");
    request.after_round = Some(1);
    let appended = fixture.adapter.control(&execution_ref, &request).await;
    assert_eq!(appended.outcome, ControlOutcome::Accepted, "{appended:?}");
    assert!(appended.starts_round);
    assert_eq!(appended.round_number, Some(2));
    wait_idle(&mut fixture, 2).await;
    assert_eq!(*fixture.idle.borrow(), 2);

    let records = stdin_records(&fixture.task_dir);
    let methods = methods(&fixture.task_dir);
    assert_eq!(
        methods,
        [
            "initialize",
            "session/new",
            "session/set_model",
            "session/prompt",
            "session/load",
            "session/prompt"
        ]
    );
    let load = &records[4];
    assert_eq!(load["params"]["sessionId"], "mock-session-1");
    assert_eq!(load["params"]["mcpServers"], serde_json::json!([]));
    assert_eq!(records[5]["params"]["sessionId"], "mock-session-1");
    assert_eq!(
        records[5]["params"]["prompt"][0]["text"], "second turn",
        "the idle Append runs in the same ACP Session without a bootstrap"
    );
    assert_eq!(
        fixture
            .adapter
            .control(&execution_ref, &close("close-1"))
            .await
            .outcome,
        ControlOutcome::Accepted
    );
    ended(&mut fixture).await;
    let late = fixture
        .adapter
        .control(&execution_ref, &append("late", "x"))
        .await;
    assert_eq!(
        (late.outcome, late.reason),
        (
            ControlOutcome::Unavailable,
            Some(ControlReason::NoLiveExecution)
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_pause_cancels_the_prompt_and_keeps_the_session_live() {
    let Some((mut fixture, submitted)) =
        launch("WAIT for pause", protocol::CompletionPolicy::Manual).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let task_dir = fixture.task_dir.clone();
    wait_for("the first prompt to reach the ACP agent", || {
        methods(&task_dir)
            .iter()
            .filter(|method| *method == "session/prompt")
            .count()
            >= 1
    })
    .await;
    let mut paused = None;
    for attempt in 0..50 {
        let answer = fixture
            .adapter
            .control(&execution_ref, &interrupt(&format!("pause-{attempt}")))
            .await;
        if answer.outcome == ControlOutcome::Accepted {
            paused = Some(answer);
            break;
        }
        assert_eq!(
            (answer.outcome, answer.reason),
            (ControlOutcome::Rejected, Some(ControlReason::NoActiveTurn)),
            "interrupt before the Round opens is rejected without writing: {answer:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let paused = paused.expect("interrupt accepted once the Round is open");
    assert_eq!(paused.round_number, Some(1));
    wait_settled(&mut fixture, 1, RoundEndReason::Interrupted).await;
    let records = stdin_records(&task_dir);
    let cancel = records
        .iter()
        .find(|record| record["method"] == "session/cancel")
        .expect("native session/cancel notification");
    assert!(
        cancel.get("id").is_none(),
        "session/cancel is a notification"
    );
    assert_eq!(cancel["params"]["sessionId"], "mock-session-1");
    assert!(
        fixture.exited.try_recv().is_err(),
        "the interrupted ACP execution stays live"
    );

    let mut request = append("after-pause", "continue");
    request.after_round = Some(1);
    let appended = fixture.adapter.control(&execution_ref, &request).await;
    assert_eq!(appended.outcome, ControlOutcome::Accepted, "{appended:?}");
    assert_eq!(appended.round_number, Some(2));
    wait_idle(&mut fixture, 2).await;
    let methods = methods(&task_dir);
    let cancel_at = methods
        .iter()
        .position(|method| method == "session/cancel")
        .unwrap();
    let load_at = methods
        .iter()
        .position(|method| method == "session/load")
        .unwrap();
    let prompts: Vec<usize> = methods
        .iter()
        .enumerate()
        .filter(|(_, method)| method.as_str() == "session/prompt")
        .map(|(index, _)| index)
        .collect();
    assert!(
        cancel_at < load_at && load_at < prompts[1],
        "the paused Session is reloaded before the next prompt: {methods:?}"
    );
    assert_eq!(
        fixture
            .adapter
            .control(&execution_ref, &close("close-after-pause"))
            .await
            .outcome,
        ControlOutcome::Accepted
    );
    ended(&mut fixture).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_abnormal_exit_terminates_the_execution() {
    let Some((mut fixture, submitted)) =
        launch("CRASH now", protocol::CompletionPolicy::Manual).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let end = ended(&mut fixture).await;
    assert_eq!(end.execution_ref, execution_ref);
    assert_eq!(end.reason, RoundEndReason::Terminated);
    assert!(
        !fixture
            .lifecycle
            .lock()
            .unwrap()
            .iter()
            .any(|event| matches!(
                event,
                LifecycleEvent::Settle {
                    reason: RoundEndReason::Idle,
                    ..
                }
            )),
        "an abnormal exit never manufactures an Idle settlement"
    );
    let raw = std::fs::read_to_string(fixture.task_dir.join("events.jsonl")).unwrap();
    assert!(raw.contains("partial"));
    let mut parser = ActivityParser::new(HarnessKind::Acp);
    for line in raw.lines() {
        parser.push_line(line);
    }
    parser.finish();
    assert_eq!(
        parser.facts().end_outcome,
        None,
        "an abnormal exit invents no native turn outcome"
    );
    assert_eq!(
        fixture.adapter.cancel(&execution_ref).await,
        CancelState::Confirmed
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_metadata_updates_before_prompt_rejection_create_no_round() {
    let Some((mut fixture, submitted)) =
        launch("REJECT_META", protocol::CompletionPolicy::Manual).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let task_dir = fixture.task_dir.clone();
    wait_for("the prompt to reach the agent", || {
        methods(&task_dir)
            .iter()
            .any(|method| method == "session/prompt")
    })
    .await;
    wait_rejected(&mut fixture).await;
    let lifecycle = fixture.lifecycle.lock().unwrap().clone();
    assert!(
        !lifecycle
            .iter()
            .any(|event| matches!(event, LifecycleEvent::Begin { .. })),
        "metadata updates and a rejected prompt never open a Round: {lifecycle:?}"
    );
    assert!(
        !lifecycle
            .iter()
            .any(|event| matches!(event, LifecycleEvent::Settle { .. })),
        "a rejected prompt creates no settle"
    );
    assert!(
        fixture.exited.try_recv().is_err(),
        "manual idle remains live after a rejected prompt"
    );
    let (activity, facts) = parse_activity(&task_dir);
    assert!(message_texts(&activity).is_empty());
    assert!(!activity
        .iter()
        .any(|data| matches!(data, protocol::ActivityData::ToolCall(_))));
    assert_eq!(facts.end_outcome, None);
    assert_eq!(
        fixture
            .adapter
            .control(&execution_ref, &close("close-reject"))
            .await
            .outcome,
        ControlOutcome::Accepted
    );
    ended(&mut fixture).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_missing_stop_reason_never_reports_completed() {
    let Some((mut fixture, submitted)) =
        launch("MISSING_STOP", protocol::CompletionPolicy::Manual).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    wait_idle(&mut fixture, 1).await;
    let (activity, facts) = parse_activity(&fixture.task_dir);
    assert_eq!(
        facts.end_outcome, None,
        "a missing stopReason is not a completed turn"
    );
    assert!(activity.iter().any(|data| matches!(
        data,
        protocol::ActivityData::Error(error) if error.text.contains("missing stopReason")
    )));
    assert_eq!(
        fixture
            .adapter
            .control(&execution_ref, &close("close-missing"))
            .await
            .outcome,
        ControlOutcome::Accepted
    );
    ended(&mut fixture).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_load_rejection_rejects_idle_append_without_sending_prompt() {
    let Some((mut fixture, submitted)) = launch_with_args(
        "first turn",
        protocol::CompletionPolicy::Manual,
        vec![
            "--profile".to_owned(),
            "acp".to_owned(),
            "--reject-load".to_owned(),
        ],
    )
    .await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    wait_idle(&mut fixture, 1).await;
    let mut request = append("idle-reject-load", "second turn");
    request.after_round = Some(1);
    let answer = fixture.adapter.control(&execution_ref, &request).await;
    assert_eq!(
        (answer.outcome, answer.reason),
        (
            ControlOutcome::Rejected,
            Some(ControlReason::NativeRejected)
        ),
        "a rejected session/load is not accepted delivery"
    );
    let repeat = fixture.adapter.control(&execution_ref, &request).await;
    assert_eq!(
        (repeat.outcome, repeat.reason),
        (answer.outcome, answer.reason),
        "the idempotent request keeps the rejected answer"
    );
    let methods = methods(&fixture.task_dir);
    assert_eq!(
        methods.iter().filter(|m| *m == "session/prompt").count(),
        1,
        "the user prompt is never sent after a rejected session/load: {methods:?}"
    );
    assert_eq!(
        methods.iter().filter(|m| *m == "session/load").count(),
        1,
        "a repeated request ID does not replay the load"
    );
    assert_eq!(*fixture.idle.borrow(), 1);
    let (activity, facts) = parse_activity(&fixture.task_dir);
    assert_eq!(message_texts(&activity), ["Hello world", "DONE"]);
    assert_eq!(facts.end_outcome, Some(protocol::RunEndOutcome::Completed));
    assert_eq!(
        fixture
            .adapter
            .control(&execution_ref, &close("close-reject-load"))
            .await
            .outcome,
        ControlOutcome::Accepted
    );
    ended(&mut fixture).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_slow_load_within_the_dedicated_bound_completes_the_idle_append() {
    let Some((mut fixture, submitted)) = launch_with_args(
        "first turn",
        protocol::CompletionPolicy::Manual,
        vec![
            "--profile".to_owned(),
            "acp".to_owned(),
            "--slow-load".to_owned(),
        ],
    )
    .await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    wait_idle(&mut fixture, 1).await;
    let mut request = append("idle-slow-load", "second turn");
    request.after_round = Some(1);
    let answer = tokio::time::timeout(
        Duration::from_secs(12),
        fixture.adapter.control(&execution_ref, &request),
    )
    .await
    .expect("the slow session/load answers within the adapter control bound");
    assert_eq!(
        answer.outcome,
        ControlOutcome::Accepted,
        "a slow load inside the dedicated bound is accepted delivery: {answer:?}"
    );
    assert!(answer.starts_round);
    assert_eq!(answer.round_number, Some(2));
    wait_idle(&mut fixture, 2).await;
    let methods = methods(&fixture.task_dir);
    assert_eq!(
        methods
            .iter()
            .filter(|method| *method == "session/load")
            .count(),
        1
    );
    assert_eq!(
        methods
            .iter()
            .filter(|method| *method == "session/prompt")
            .count(),
        2
    );
    assert_eq!(
        fixture
            .adapter
            .control(&execution_ref, &close("close-slow-load"))
            .await
            .outcome,
        ControlOutcome::Accepted
    );
    ended(&mut fixture).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_load_timeout_makes_idle_append_uncertain() {
    let Some((mut fixture, submitted)) = launch_with_args(
        "first turn",
        protocol::CompletionPolicy::Manual,
        vec![
            "--profile".to_owned(),
            "acp".to_owned(),
            "--ignore-load".to_owned(),
        ],
    )
    .await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    wait_idle(&mut fixture, 1).await;
    let mut request = append("idle-timeout-load", "second turn");
    request.after_round = Some(1);
    let answer = tokio::time::timeout(
        Duration::from_secs(15),
        fixture.adapter.control(&execution_ref, &request),
    )
    .await
    .expect("load bound answered");
    assert_eq!(
        (answer.outcome, answer.reason),
        (
            ControlOutcome::Uncertain,
            Some(ControlReason::NativeDeliveryUnknown)
        ),
        "an unanswered staged load is uncertain, never accepted"
    );
    assert_eq!(
        methods(&fixture.task_dir)
            .iter()
            .filter(|m| *m == "session/prompt")
            .count(),
        1,
        "no session/prompt was sent when session/load was unanswered"
    );
    assert_eq!(*fixture.idle.borrow(), 1);
    let _ = fixture.adapter.cancel(&execution_ref).await;
    ended(&mut fixture).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_agent_without_load_session_uses_direct_prompt() {
    let Some((mut fixture, submitted)) = launch_with_args(
        "first turn",
        protocol::CompletionPolicy::Manual,
        vec![
            "--profile".to_owned(),
            "acp".to_owned(),
            "--no-load".to_owned(),
        ],
    )
    .await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    wait_idle(&mut fixture, 1).await;
    let mut request = append("idle-direct", "second turn");
    request.after_round = Some(1);
    let answer = fixture.adapter.control(&execution_ref, &request).await;
    assert_eq!(answer.outcome, ControlOutcome::Accepted, "{answer:?}");
    assert_eq!(answer.round_number, Some(2));
    wait_idle(&mut fixture, 2).await;
    let methods = methods(&fixture.task_dir);
    assert!(
        !methods.iter().any(|method| method == "session/load"),
        "loadSession false forbids session/load: {methods:?}"
    );
    assert_eq!(
        methods
            .iter()
            .filter(|method| *method == "session/prompt")
            .count(),
        2
    );
    let (activity, facts) = parse_activity(&fixture.task_dir);
    assert_eq!(
        message_texts(&activity),
        ["Hello world", "DONE", "Hello world", "DONE"]
    );
    assert_eq!(facts.end_outcome, Some(protocol::RunEndOutcome::Completed));
    assert_eq!(
        fixture
            .adapter
            .control(&execution_ref, &close("close-no-load"))
            .await
            .outcome,
        ControlOutcome::Accepted
    );
    ended(&mut fixture).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_rejects_an_unsupported_initialize_protocol_version() {
    let Some((_fixture, submitted)) = launch_with_args(
        "first turn",
        protocol::CompletionPolicy::Manual,
        vec![
            "--profile".to_owned(),
            "acp".to_owned(),
            "--bad-version".to_owned(),
        ],
    )
    .await
    else {
        return;
    };
    let error = submitted.expect_err("unsupported protocolVersion refuses the launch");
    assert!(error.to_string().contains("protocolVersion"), "{error}");
    assert!(
        matches!(
            error,
            AdapterError::Start {
                start_failure: true,
                ..
            }
        ),
        "an explicit open rejection carries the start-failure classification: {error:?}"
    );
}
