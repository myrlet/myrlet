//! The native Harness Adapter against scripted fake Harness executables that speak the Pi
//! RPC, Claude Code Stream JSON and Codex App Server protocols over stdin/stdout.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use execution::{
    ActivityParser, AdapterError, ExecutorAdapter, HandlingEnded, HarnessCliAdapter, HarnessKind,
    SubmitRequest,
};
use protocol::{
    CancelState, ControlOperation, ControlOutcome, ControlReason, ExecutionRef, TaskControlPayload,
    TaskDefinition, TaskId,
};
use serde_json::Value;
use tokio::sync::mpsc;

mod support;

const FAKE: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/native/fake_harness.py"
);

struct Fixture {
    _temp: tempfile::TempDir,
    task_dir: PathBuf,
    adapter: HarnessCliAdapter,
    exited: mpsc::Receiver<HandlingEnded>,
    idle: tokio::sync::watch::Receiver<u32>,
}

fn python() -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_str()?
        .split(':')
        .map(|dir| Path::new(dir).join("python3"))
        .find(|path| path.is_file())
}

/// A fake Harness executable in its own directory (outside the Task directory).
fn fake_program(root: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt;
    let python = python()?;
    let bin = root.join("bin");
    std::fs::create_dir(&bin).unwrap();
    let program = bin.join("fake-harness");
    std::fs::write(
        &program,
        format!(
            "#!/bin/sh\nexec '{}' -I '{FAKE}' \"$@\"\n",
            python.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o700)).unwrap();
    Some(program)
}

fn request(
    task_dir: &Path,
    prompt: &str,
    policy: protocol::CompletionPolicy,
    lifecycle: execution::LifecycleSender,
) -> SubmitRequest {
    let task: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Native",
        "prompt": "unused",
        "execution": {"preferredModel": "model-x", "completionPolicy": policy},
    }))
    .unwrap();
    SubmitRequest {
        task_id: TaskId::new("N4B7A84A56W85H5E"),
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
    kind: HarnessKind,
    prompt: &str,
) -> Option<(Fixture, Result<ExecutionRef, AdapterError>)> {
    launch_with(kind, prompt, protocol::CompletionPolicy::Auto).await
}

async fn launch_with(
    kind: HarnessKind,
    prompt: &str,
    policy: protocol::CompletionPolicy,
) -> Option<(Fixture, Result<ExecutionRef, AdapterError>)> {
    let temp = tempfile::tempdir().unwrap();
    let Some(program) = fake_program(temp.path()) else {
        eprintln!("python3 is not on PATH; skipping the native protocol test");
        return None;
    };
    let task_dir = support::tasks_dir(temp.path()).join("N4B7A84A56W85H5E");
    protocol::ensure_private_dir(&task_dir).unwrap();
    let adapter = HarnessCliAdapter::new(kind, Some(program));
    let (on_exit, exited) = mpsc::channel(4);
    let (lifecycle, mut events) = mpsc::unbounded_channel::<execution::RoundSignal>();
    let (idle_tx, idle) = tokio::sync::watch::channel(0);
    tokio::spawn(async move {
        while let Some(signal) = events.recv().await {
            if let protocol::LifecycleEvent::Settle {
                round_number,
                reason: protocol::RoundEndReason::Idle,
                ..
            } = signal.event
            {
                idle_tx.send_replace(round_number);
            }
            let _ = signal.persisted.send(());
        }
    });
    let submitted = adapter
        .submit(request(&task_dir, prompt, policy, lifecycle), on_exit)
        .await;
    let fixture = Fixture {
        _temp: temp,
        task_dir,
        adapter,
        exited,
        idle,
    };
    Some((fixture, submitted))
}

fn append(id: &str, message: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("N4B7A84A56W85H5E"),
        request_id: id.to_owned(),
        operation: ControlOperation::Append,
        message: Some(message.to_owned()),
        after_round: None,
    }
}

fn interrupt(id: &str) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("N4B7A84A56W85H5E"),
        request_id: id.to_owned(),
        operation: ControlOperation::Interrupt,
        message: None,
        after_round: None,
    }
}

/// Every stdin record the fake received, in order.
fn stdin_records(task_dir: &Path) -> Vec<Value> {
    std::fs::read_to_string(task_dir.join("stdin.log"))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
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

/// The prompt reaches the Harness over stdin, the launch is the native one in the Task
/// directory, and stdout lands unchanged in `events.jsonl`.
async fn assert_native_launch(kind: HarnessKind, prompt_field: impl Fn(&Value) -> Option<String>) {
    let Some((mut fixture, submitted)) = launch(kind, "say PONG").await else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let end = ended(&mut fixture).await;
    assert_eq!(end.execution_ref, execution_ref, "{kind:?}");
    let dir = &fixture.task_dir;
    let argv: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("argv.json")).unwrap()).unwrap();
    assert_eq!(
        argv,
        execution::launch_args(kind, Some("model-x")),
        "{kind:?}"
    );
    assert!(
        !argv.iter().any(|arg| arg.contains("PONG")),
        "never argv: {argv:?}"
    );
    let cwd = std::fs::read_to_string(dir.join("cwd.txt")).unwrap();
    assert_eq!(
        std::fs::canonicalize(cwd).unwrap(),
        std::fs::canonicalize(dir).unwrap()
    );
    let prompts: Vec<String> = stdin_records(dir)
        .iter()
        .filter_map(&prompt_field)
        .collect();
    assert_eq!(
        prompts,
        vec!["say PONG".to_owned()],
        "{kind:?}: exactly once over stdin"
    );
    assert_eq!(
        std::fs::read(dir.join("events.jsonl")).unwrap(),
        std::fs::read(dir.join("stdout.copy")).unwrap(),
        "{kind:?}: events.jsonl holds the exact stdout bytes and nothing else"
    );
    let answer = fixture
        .adapter
        .control(&execution_ref, &append("after", "late"))
        .await;
    assert_eq!(answer.outcome, ControlOutcome::Unavailable);
    assert_eq!(answer.reason, Some(ControlReason::NoLiveExecution));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pi_runs_over_rpc_and_closes_after_settlement() {
    assert_native_launch(HarnessKind::Pi, |record| {
        (record["type"] == "prompt").then(|| record["message"].as_str().unwrap().to_owned())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_runs_over_stream_json_and_closes_after_result() {
    assert_native_launch(HarnessKind::Claude, |record| {
        (record["type"] == "user")
            .then(|| record["message"]["content"].as_str().unwrap().to_owned())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_opens_a_thread_then_runs_one_turn() {
    assert_native_launch(HarnessKind::Codex, |record| {
        (record["method"] == "turn/start").then(|| {
            record["params"]["input"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pi_queues_follow_ups_over_rpc() {
    let Some((mut fixture, submitted)) = launch(HarnessKind::Pi, "WAIT for me").await else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let adapter = &fixture.adapter;
    let follow = adapter
        .control(&execution_ref, &append("f1", "later"))
        .await;
    assert_eq!(follow.outcome, ControlOutcome::Accepted);
    let repeat = adapter
        .control(&execution_ref, &append("f1", "later"))
        .await;
    assert_eq!(
        (repeat.outcome, repeat.reason),
        (follow.outcome, follow.reason),
        "a repeated request ID returns the recorded outcome"
    );
    assert_eq!(adapter.cancel(&execution_ref).await, CancelState::Confirmed);
    ended(&mut fixture).await;
    let records = stdin_records(&fixture.task_dir);
    let dismissed = records
        .iter()
        .find(|record| record["type"] == "extension_ui_response")
        .expect("the dialog is answered");
    assert_eq!(
        (&dismissed["id"], &dismissed["cancelled"]),
        (&Value::from("ui-1"), &Value::Bool(true))
    );
    let kinds: Vec<&str> = records
        .iter()
        .filter(|record| record["type"] != "extension_ui_response")
        .map(|record| record["type"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, ["get_state", "prompt", "follow_up"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pi_withdraws_its_queue_then_aborts_without_ending_the_execution() {
    let Some((mut fixture, submitted)) = launch_with(
        HarnessKind::Pi,
        "WAIT for me",
        protocol::CompletionPolicy::Auto,
    )
    .await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let adapter = &fixture.adapter;
    let task_dir = fixture.task_dir.clone();
    wait_for("the prompt", || {
        stdin_records(&task_dir)
            .iter()
            .any(|record| record["type"] == "prompt")
    })
    .await;
    // The prompt may reach stdin before the adapter observes `agent_start` and opens
    // Round 1; an Interrupt during that brief starting window is rejected without writing.
    let mut paused = None;
    for attempt in 0..50 {
        let answer = adapter
            .control(&execution_ref, &interrupt(&format!("pause-{attempt}")))
            .await;
        if answer.outcome == ControlOutcome::Accepted {
            paused = Some(answer);
            break;
        }
        assert_eq!(
            (answer.outcome, answer.reason),
            (ControlOutcome::Rejected, Some(ControlReason::NoActiveTurn)),
            "interrupt before the Round opens is a clean no-write rejection: {answer:?}"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let answer = paused.expect("interrupt accepted once the Round is open");
    assert_eq!(answer.round_number, Some(1));
    // The live execution remains usable: no close/exit; a later Append starts a new turn.
    let records = stdin_records(&task_dir);
    let kinds: Vec<&str> = records
        .iter()
        .map(|record| record["type"].as_str().unwrap())
        .collect();
    let clear = kinds
        .iter()
        .position(|kind| *kind == "clear_queue")
        .expect("clear_queue issued");
    let abort = kinds
        .iter()
        .position(|kind| *kind == "abort")
        .expect("abort issued");
    assert!(
        clear < abort,
        "withdraw the pending queue before aborting: {kinds:?}"
    );
    assert!(fixture.exited.try_recv().is_err(), "the Session stays live");
    let appended = adapter
        .control(&execution_ref, &append("next", "continue"))
        .await;
    assert_eq!(appended.outcome, ControlOutcome::Accepted, "{appended:?}");
    assert!(appended.starts_round);
    wait_for("the continuation prompt", || {
        stdin_records(&task_dir)
            .iter()
            .filter(|record| record["type"] == "prompt")
            .count()
            >= 2
    })
    .await;
    assert_eq!(adapter.cancel(&execution_ref).await, CancelState::Confirmed);
    ended(&mut fixture).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_declines_active_follow_ups_and_interrupt() {
    let Some((mut fixture, submitted)) = launch(HarnessKind::Claude, "WAIT here").await else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let adapter = &fixture.adapter;
    let paused = adapter.control(&execution_ref, &interrupt("p")).await;
    assert_eq!(paused.outcome, ControlOutcome::Unsupported);
    assert_eq!(paused.reason, Some(ControlReason::NotSupported));
    let follow = adapter
        .control(&execution_ref, &append("f", "next time"))
        .await;
    assert_eq!(follow.outcome, ControlOutcome::Unsupported);
    assert_eq!(follow.reason, Some(ControlReason::NotSupported));
    let repeat = adapter
        .control(&execution_ref, &append("f", "next time"))
        .await;
    assert_eq!(
        (repeat.outcome, repeat.reason),
        (follow.outcome, follow.reason)
    );
    wait_for("the CLI request to be answered", || {
        stdin_records(&fixture.task_dir)
            .iter()
            .any(|record| record["type"] == "control_response")
    })
    .await;
    assert_eq!(adapter.cancel(&execution_ref).await, CancelState::Confirmed);
    ended(&mut fixture).await;
    let records = stdin_records(&fixture.task_dir);
    let declined = records
        .iter()
        .find(|record| record["type"] == "control_response")
        .expect("the CLI request is answered");
    assert_eq!(declined["response"]["subtype"], "error");
    assert_eq!(declined["response"]["request_id"], "cli-1");
    let users: Vec<&str> = records
        .iter()
        .filter(|record| record["type"] == "user")
        .map(|record| record["message"]["content"].as_str().unwrap())
        .collect();
    assert_eq!(users, ["WAIT here"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_interrupts_the_active_turn_and_rejects_active_follow_ups() {
    let Some((mut fixture, submitted)) = launch(HarnessKind::Codex, "WAIT now").await else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let adapter = &fixture.adapter;
    let task_dir = fixture.task_dir.clone();
    wait_for("the turn to start", || {
        stdin_records(&task_dir)
            .iter()
            .any(|record| record["method"] == "turn/start")
    })
    .await;
    // The turn id arrives with the turn/start response.
    wait_for("the turn id", || {
        stdin_records(&task_dir)
            .iter()
            .any(|record| record["method"] == "turn/start")
    })
    .await;
    let follow = adapter.control(&execution_ref, &append("f", "next")).await;
    assert_eq!(follow.outcome, ControlOutcome::Unsupported);
    assert_eq!(follow.reason, Some(ControlReason::NotSupported));
    let mut paused = None;
    for attempt in 0..50 {
        let answer = adapter
            .control(&execution_ref, &interrupt(&format!("p{attempt}")))
            .await;
        if answer.outcome == ControlOutcome::Accepted {
            paused = Some(answer);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(paused.expect("interrupt accepted").round_number, Some(1));
    assert!(
        stdin_records(&task_dir)
            .iter()
            .any(|record| record["method"] == "turn/interrupt"),
        "native turn/interrupt is used"
    );
    assert!(fixture.exited.try_recv().is_err(), "the Session stays live");
    assert_eq!(adapter.cancel(&execution_ref).await, CancelState::Confirmed);
    ended(&mut fixture).await;
    let records = stdin_records(&fixture.task_dir);
    let methods: Vec<&str> = records
        .iter()
        .filter_map(|record| record["method"].as_str())
        .collect();
    assert_eq!(&methods[..3], ["initialize", "initialized", "thread/start"]);
    let start = records
        .iter()
        .find(|r| r["method"] == "thread/start")
        .unwrap();
    assert_eq!(start["params"]["approvalPolicy"], "never");
    assert_eq!(start["params"]["sandbox"], "danger-full-access");
    assert_eq!(start["params"]["model"], "model-x");
    assert!(records
        .iter()
        .any(|r| r["id"] == 0 && r["result"]["decision"] == "decline"));
    let turns: Vec<&str> = records
        .iter()
        .filter(|r| r["method"] == "turn/start")
        .map(|r| r["params"]["input"][0]["text"].as_str().unwrap())
        .collect();
    assert_eq!(turns, ["WAIT now"], "no synthetic turn starts");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_still_confirms_termination_of_a_live_native_execution() {
    let Some((mut fixture, submitted)) = launch(HarnessKind::Pi, "WAIT forever").await else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let task_dir = fixture.task_dir.clone();
    wait_for("the prompt", || !stdin_records(&task_dir).is_empty()).await;
    assert_eq!(
        fixture.adapter.cancel(&execution_ref).await,
        CancelState::Confirmed
    );
    assert_eq!(ended(&mut fixture).await.execution_ref, execution_ref);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pi_queries_its_state_first_so_the_run_records_the_session() {
    let Some((mut fixture, submitted)) = launch(HarnessKind::Pi, "say hi").await else {
        return;
    };
    submitted.expect("submit");
    ended(&mut fixture).await;
    let records = stdin_records(&fixture.task_dir);
    assert_eq!(records[0]["type"], "get_state", "queried before the prompt");
    assert_eq!(records[1]["type"], "prompt");
    let mut parser = ActivityParser::new(HarnessKind::Pi);
    let events = std::fs::read(fixture.task_dir.join("events.jsonl")).unwrap();
    for line in String::from_utf8_lossy(&events).lines() {
        parser.push_line(line);
    }
    parser.finish();
    assert_eq!(
        parser.facts().session_id.as_deref(),
        Some("fake-pi-session")
    );
    assert_eq!(parser.facts().model.as_deref(), Some("model-x"));
}

/// Wait for an observed settlement before sending exactly one continuation. Pi can
/// legitimately accept a follow-up while running, so observing stdin alone is insufficient.
async fn append_when_idle(
    fixture: &mut Fixture,
    execution_ref: &ExecutionRef,
    prior: u32,
    message: &str,
) -> protocol::ControlAnswer {
    tokio::time::timeout(
        Duration::from_secs(5),
        fixture.idle.wait_for(|number| *number == prior),
    )
    .await
    .expect("idle boundary")
    .unwrap();
    let mut request = append(&format!("idle-{prior}"), message);
    request.after_round = Some(prior);
    fixture.adapter.control(execution_ref, &request).await
}

async fn assert_idle_append_then_close(
    kind: HarnessKind,
    prompt_record: impl Fn(&Value) -> Option<String>,
) {
    let Some((mut fixture, submitted)) =
        launch_with(kind, "first turn", protocol::CompletionPolicy::Manual).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    wait_for("the first prompt to reach the Harness", || {
        stdin_records(&fixture.task_dir)
            .iter()
            .filter_map(&prompt_record)
            .count()
            >= 1
    })
    .await;
    let appended = append_when_idle(&mut fixture, &execution_ref, 1, "second turn").await;
    assert_eq!(appended.outcome, ControlOutcome::Accepted, "{kind:?}");
    assert!(
        appended.starts_round,
        "{kind:?}: an idle continuation names the anticipated Round"
    );
    assert_eq!(appended.round_number, Some(2), "{kind:?}");
    // The acknowledgement precedes the native write; wait for the second prompt to land.
    wait_for("the idle Append to reach the Harness", || {
        stdin_records(&fixture.task_dir)
            .iter()
            .filter_map(&prompt_record)
            .count()
            >= 2
    })
    .await;
    let records = stdin_records(&fixture.task_dir);
    let prompts: Vec<String> = records.iter().filter_map(&prompt_record).collect();
    assert_eq!(
        prompts,
        vec!["first turn".to_owned(), "second turn".to_owned()],
        "{kind:?}: the startup prompt runs once, then the idle Append runs the next turn"
    );
    // A second idle Append runs a third turn on the same execution.
    let again = append_when_idle(&mut fixture, &execution_ref, 2, "third turn").await;
    let adapter = &fixture.adapter;
    assert_eq!(again.round_number, Some(3), "{kind:?}");
    wait_for("the second idle Append to reach the Harness", || {
        stdin_records(&fixture.task_dir)
            .iter()
            .filter_map(&prompt_record)
            .count()
            >= 3
    })
    .await;
    let prompts: Vec<String> = stdin_records(&fixture.task_dir)
        .iter()
        .filter_map(&prompt_record)
        .collect();
    assert_eq!(
        prompts,
        vec![
            "first turn".to_owned(),
            "second turn".to_owned(),
            "third turn".to_owned()
        ],
        "{kind:?}: each idle Append runs one new turn on the same Session"
    );
    // An explicit Close drains and ends the same execution.
    let close = TaskControlPayload {
        task_id: TaskId::new("N4B7A84A56W85H5E"),
        request_id: "close-1".into(),
        operation: ControlOperation::Close,
        message: None,
        after_round: None,
    };
    let closed = adapter.control(&execution_ref, &close).await;
    assert_eq!(
        closed.outcome,
        ControlOutcome::Accepted,
        "{kind:?}: {closed:?}"
    );
    ended(&mut fixture).await;
    // A settled-and-closed execution accepts no further Append.
    let late = fixture
        .adapter
        .control(&execution_ref, &append("late", "x"))
        .await;
    assert_eq!(late.outcome, ControlOutcome::Unavailable, "{kind:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pi_idle_append_runs_another_turn_then_close() {
    assert_idle_append_then_close(HarnessKind::Pi, |record| {
        (record["type"] == "prompt").then(|| record["message"].as_str().unwrap().to_owned())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_idle_append_runs_another_turn_then_close() {
    assert_idle_append_then_close(HarnessKind::Claude, |record| {
        (record["type"] == "user")
            .then(|| record["message"]["content"].as_str().unwrap().to_owned())
    })
    .await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_idle_append_runs_another_turn_then_close() {
    assert_idle_append_then_close(HarnessKind::Codex, |record| {
        (record["method"] == "turn/start").then(|| {
            record["params"]["input"][0]["text"]
                .as_str()
                .unwrap()
                .to_owned()
        })
    })
    .await;
}
