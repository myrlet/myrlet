//! The native Harness Adapter against scripted fake Harness executables that speak the Pi
//! RPC, Claude Code Stream JSON and Codex App Server protocols over stdin/stdout.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use myrlet_protocol::{
    AppendDelivery, CancelState, ControlAnswer, ControlOperation, ControlOutcome, ControlReason,
    ExecutionCondition, ExecutionRef, TaskControlPayload, TaskDefinition, TaskId,
};
use myrlet_worker::{
    ActivityParser, AdapterError, ExecutorAdapter, HandlingEnded, HarnessCliAdapter, HarnessKind,
    NativeSessionStart, SubmitRequest,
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

fn request(task_dir: &Path, prompt: &str, session: NativeSessionStart) -> SubmitRequest {
    let task: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "Native",
        "prompt": "unused",
        "execution": {"preferredModel": "model-x"},
    }))
    .unwrap();
    SubmitRequest {
        task_id: TaskId::new("task_native"),
        task,
        task_dir: task_dir.to_path_buf(),
        executor_kind: HarnessKind::Pi.executor_kind(),
        startup_prompt: prompt.to_owned(),
        hub_url: None,
        hub_ca_file: None,
        native_session: session,
        previous_task: None,
    }
}

async fn launch(
    kind: HarnessKind,
    prompt: &str,
    session: NativeSessionStart,
) -> Option<(Fixture, Result<ExecutionRef, AdapterError>)> {
    let temp = tempfile::tempdir().unwrap();
    let Some(program) = fake_program(temp.path()) else {
        eprintln!("python3 is not on PATH; skipping the native protocol test");
        return None;
    };
    let task_dir = support::tasks_dir(temp.path()).join("task_native");
    myrlet_protocol::ensure_private_dir(&task_dir).unwrap();
    let adapter = HarnessCliAdapter::new(kind, Some(program));
    let (on_exit, exited) = mpsc::channel(4);
    let submitted = adapter
        .submit(request(&task_dir, prompt, session), on_exit)
        .await;
    let fixture = Fixture {
        _temp: temp,
        task_dir,
        adapter,
        exited,
    };
    Some((fixture, submitted))
}

fn control(id: &str, operation: ControlOperation, message: Option<&str>) -> TaskControlPayload {
    TaskControlPayload {
        task_id: TaskId::new("task_native"),
        request_id: id.to_owned(),
        operation,
        message: message.map(str::to_owned),
        delivery: None,
    }
}

fn append(id: &str, message: &str, delivery: AppendDelivery) -> TaskControlPayload {
    TaskControlPayload {
        delivery: Some(delivery),
        ..control(id, ControlOperation::Append, Some(message))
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

fn condition(answer: &ControlAnswer) -> ExecutionCondition {
    answer.state.as_ref().expect("live state").condition
}

/// The prompt reaches the Harness over stdin, the launch is the native one in the Task
/// directory, and stdout lands unchanged in `events.jsonl`.
async fn assert_native_launch(kind: HarnessKind, prompt_field: impl Fn(&Value) -> Option<String>) {
    let Some((mut fixture, submitted)) = launch(kind, "say PONG", NativeSessionStart::Fresh).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let end = ended(&mut fixture).await;
    assert_eq!(end.execution_ref, execution_ref, "{kind:?}");
    let dir = &fixture.task_dir;
    let argv: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(dir.join("argv.json")).unwrap()).unwrap();
    assert_eq!(argv, kind.launch_args(Some("model-x"), None), "{kind:?}");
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
        .control(
            &execution_ref,
            &control("after", ControlOperation::Status, None),
        )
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
async fn pi_pause_resume_and_append_over_rpc() {
    let Some((mut fixture, submitted)) =
        launch(HarnessKind::Pi, "WAIT for me", NativeSessionStart::Fresh).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let adapter = &fixture.adapter;
    let steer = adapter
        .control(
            &execution_ref,
            &append("s1", "steer now", AppendDelivery::Steer),
        )
        .await;
    assert_eq!(
        (steer.outcome, steer.delivery),
        (ControlOutcome::Accepted, Some(AppendDelivery::Steer))
    );
    let pause = adapter
        .control(
            &execution_ref,
            &control("p1", ControlOperation::Pause, None),
        )
        .await;
    assert_eq!(pause.outcome, ControlOutcome::Accepted, "{pause:?}");
    assert_eq!(condition(&pause), ExecutionCondition::Paused);
    assert!(pause.state.as_ref().unwrap().wait_deadline_ms.is_some());
    let held = adapter
        .control(
            &execution_ref,
            &append("f1", "later", AppendDelivery::FollowUp),
        )
        .await;
    assert_eq!(held.reason, Some(ControlReason::HeldByWorker));
    let repeat = adapter
        .control(
            &execution_ref,
            &control("p1", ControlOperation::Pause, None),
        )
        .await;
    assert_eq!(
        (repeat.outcome, repeat.reason),
        (pause.outcome, pause.reason),
        "a repeated request ID returns the recorded outcome"
    );
    assert_eq!(
        repeat.state.as_ref().unwrap().held_messages,
        1,
        "with the live state, not the recorded one"
    );
    let resume = adapter
        .control(
            &execution_ref,
            &control("r1", ControlOperation::Resume, None),
        )
        .await;
    assert_eq!(resume.outcome, ControlOutcome::Accepted, "{resume:?}");
    assert_eq!(resume.state.as_ref().unwrap().wait_deadline_ms, None);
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
    let commands: Vec<&Value> = records
        .iter()
        .filter(|record| record["type"] != "extension_ui_response")
        .collect();
    let kinds: Vec<&str> = commands
        .iter()
        .map(|record| record["type"].as_str().unwrap())
        .collect();
    assert_eq!(
        kinds,
        [
            "get_state",
            "prompt",
            "steer",
            "clear_queue",
            "abort",
            "prompt"
        ],
        "the queue is withdrawn before abort and the held message resumes"
    );
    assert_eq!(commands[5]["message"], "later");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn claude_pause_holds_follow_ups_and_declines_cli_requests() {
    let Some((mut fixture, submitted)) =
        launch(HarnessKind::Claude, "WAIT here", NativeSessionStart::Fresh).await
    else {
        return;
    };
    let execution_ref = submitted.expect("submit");
    let adapter = &fixture.adapter;
    let steer = adapter
        .control(&execution_ref, &append("s", "x", AppendDelivery::Steer))
        .await;
    assert_eq!(steer.outcome, ControlOutcome::Unsupported);
    let pause = adapter
        .control(&execution_ref, &control("p", ControlOperation::Pause, None))
        .await;
    assert_eq!(pause.outcome, ControlOutcome::Accepted, "{pause:?}");
    let resume = adapter
        .control(
            &execution_ref,
            &control("r", ControlOperation::Resume, Some("carry on")),
        )
        .await;
    assert_eq!(resume.outcome, ControlOutcome::Accepted, "{resume:?}");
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
    assert_eq!(users, ["WAIT here", "carry on"]);
    assert!(records
        .iter()
        .any(|record| record["request"]["subtype"] == "interrupt"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn codex_pause_reports_tools_may_continue_and_steers_the_active_turn() {
    let Some((mut fixture, submitted)) =
        launch(HarnessKind::Codex, "WAIT now", NativeSessionStart::Fresh).await
    else {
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
    let mut steer = None;
    for attempt in 0..50 {
        let answer = adapter
            .control(
                &execution_ref,
                &append(&format!("s{attempt}"), "focus", AppendDelivery::Steer),
            )
            .await;
        if answer.outcome == ControlOutcome::Accepted {
            steer = Some(answer);
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(steer.unwrap().delivery, Some(AppendDelivery::Steer));
    let follow = adapter
        .control(
            &execution_ref,
            &append("f", "next", AppendDelivery::FollowUp),
        )
        .await;
    assert_eq!(follow.reason, Some(ControlReason::HeldByWorker));
    let pause = adapter
        .control(&execution_ref, &control("p", ControlOperation::Pause, None))
        .await;
    assert_eq!(pause.outcome, ControlOutcome::Accepted, "{pause:?}");
    assert_eq!(pause.reason, Some(ControlReason::ToolsMayContinue));
    assert!(!pause.state.as_ref().unwrap().capabilities.pause_stops_tools);
    let resume = adapter
        .control(
            &execution_ref,
            &control("r", ControlOperation::Resume, None),
        )
        .await;
    assert_eq!(resume.outcome, ControlOutcome::Accepted, "{resume:?}");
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
    assert_eq!(
        turns,
        ["WAIT now", "next"],
        "the held follow-up resumes the paused turn"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_busy_codex_thread_is_a_confirmed_start_failure() {
    let session = NativeSessionStart::Restore {
        session_id: "busy".into(),
    };
    let Some((fixture, submitted)) = launch(HarnessKind::Codex, "never sent", session).await else {
        return;
    };
    let error = submitted.expect_err("the native Session open is refused");
    assert!(error.to_string().contains("busy"), "{error}");
    let records = stdin_records(&fixture.task_dir);
    assert!(
        records.iter().all(|r| r["method"] != "turn/start"),
        "no startup prompt was delivered"
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_still_confirms_termination_of_a_live_native_execution() {
    let Some((mut fixture, submitted)) =
        launch(HarnessKind::Pi, "WAIT forever", NativeSessionStart::Fresh).await
    else {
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
async fn restore_ids_are_refused_before_launch_and_unknown_executions_lost() {
    let pi = NativeSessionStart::Restore {
        session_id: "abc".into(),
    };
    let Some((fixture, submitted)) = launch(HarnessKind::Pi, "x", pi).await else {
        return;
    };
    assert!(matches!(submitted, Err(AdapterError::Start { .. })));
    assert!(
        !fixture.task_dir.join("argv.json").exists(),
        "nothing was launched"
    );
    let flag = NativeSessionStart::Restore {
        session_id: "--dangerous".into(),
    };
    let (fixture, submitted) = launch(HarnessKind::Claude, "x", flag).await.unwrap();
    assert!(matches!(submitted, Err(AdapterError::Start { .. })));
    let unknown = fixture
        .adapter
        .control(
            &ExecutionRef::new("exec_unknown"),
            &control("q", ControlOperation::Status, None),
        )
        .await;
    assert_eq!(
        (unknown.outcome, unknown.reason),
        (
            ControlOutcome::Unavailable,
            Some(ControlReason::ControlChannelLost)
        )
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn pi_queries_its_state_first_so_the_run_records_the_session() {
    let Some((mut fixture, submitted)) =
        launch(HarnessKind::Pi, "say hi", NativeSessionStart::Fresh).await
    else {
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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_refused_claude_restore_is_a_confirmed_start_failure() {
    // `refused` reads the prompt then exits; `gone` exits before reading stdin at all.
    for session_id in ["refused", "gone"] {
        let session = NativeSessionStart::Restore {
            session_id: session_id.into(),
        };
        let Some((_fixture, submitted)) = launch(HarnessKind::Claude, "hello", session).await
        else {
            return;
        };
        let error = submitted.expect_err("the restore never started");
        assert!(
            matches!(error, AdapterError::Start { .. }),
            "{session_id}: {error}"
        );
    }
    let session = NativeSessionStart::Restore {
        session_id: "known".into(),
    };
    let (mut fixture, submitted) = launch(HarnessKind::Claude, "hello", session).await.unwrap();
    submitted.expect("a restore that reports system/init opens");
    ended(&mut fixture).await;
}
