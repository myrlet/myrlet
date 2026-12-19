//! Issue #200: the claim-captured Context served by `myrlet context`, the minimal startup
//! bootstrap, and the explicit refusal of an oversized Context. Stand-ins record the actual
//! argv and the native stdin frame carrying the prompt, so no paid model is invoked.
#![cfg(unix)]

use crate::support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use execution::WorkerConfig;
use protocol::ExecutorKind;
use protocol::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use protocol::{LocalCommand, LocalReply, TaskId, MAX_LOCAL_REPLY_BYTES};
use serde_json::json;
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;

use support::{ClaimFixture, Report};

const TASK_ID: &str = "52GF097QE7ZYE9X3";
const SPACE_ID: &str = "space_200";
const HUB_PROMPT: &str = "HUB-CONTEXT-200: shared collaboration rules.";
const SPACE_PROMPT: &str = "SPACE-CONTEXT-200: follow the shared space rules.";
const WORKER_PROMPT: &str = "WORKER-CONTEXT-200: this is the Mac mini.";
const TASK_PROMPT: &str =
    "\n  ORIGINAL-TASK-PROMPT-200: preserve this text byte for byte.\n\n\tKeep the trailing whitespace:   \n";

fn fixture() -> ClaimFixture {
    ClaimFixture {
        completion_policy: None,
        timeout_seconds: None,
        preferred_executor_name: None,
        preferred_model: None,
        space_id: SPACE_ID.to_owned(),
        hub_prompt: Some(HUB_PROMPT.to_owned()),
        space_prompt: Some(SPACE_PROMPT.to_owned()),
        worker_prompt: Some(WORKER_PROMPT.to_owned()),
        title: "Context fixture".to_owned(),
        task_prompt: TASK_PROMPT.to_owned(),
        source_task_id: None,
    }
}

/// The exact bootstrap text with the Task ID substituted.
fn expected_bootstrap(task_id: &str) -> String {
    format!("Run myrlet context {task_id}.\n")
}

/// Start one Worker runtime over `home` and return its handle plus the shutdown sender.
fn spawn_worker(
    home: &MyrletHome,
    hub: &support::StubHub,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    spawn_worker_at(home, &hub.url)
}

/// Start one Worker runtime pointed at `hub_url` (which may be unreachable).
fn spawn_worker_at(
    home: &MyrletHome,
    hub_url: &str,
) -> (
    tokio::task::JoinHandle<Result<(), worker::RuntimeError>>,
    watch::Sender<bool>,
) {
    let yaml = format!("hub: {hub_url}\nslots: 1\nexecutors:\n  - kind: process\n    path: true\n");
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");
    let config = WorkerConfig::load(&home.worker_config()).expect("Worker configuration");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    (worker, shutdown)
}

/// Send one `context` command over the Worker's control socket.
fn context(home: &MyrletHome, task_id: &str) -> LocalReply {
    protocol::send(
        &home.worker_control_socket(),
        &LocalCommand::Context {
            task_id: TaskId::new(task_id).unwrap(),
        },
    )
    .expect("control socket reachable")
}

/// Wait until the Worker's control socket accepts a connection and answers a probe.
async fn wait_for_socket(home: &MyrletHome) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while protocol::send(
        &home.worker_control_socket(),
        &LocalCommand::ResultCheck {
            task_id: TaskId::new("8P49YYC9M3NRRYPK").unwrap(),
        },
    )
    .is_err()
    {
        assert!(tokio::time::Instant::now() < deadline, "control socket");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Claim `TASK_ID` through the stub Hub and return once the Worker registered it.
async fn claim_task(hub: &mut support::StubHub, home: &MyrletHome) {
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK_ID));
    let registered = home.worker_tasks_dir().join(TASK_ID).join("task.json");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !registered.exists() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the Task was never registered"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn context_returns_all_four_sections_from_the_claim_snapshot() {
    let mut hub = support::start_with_claim_fixture(ExecutorKind::Process, fixture()).await;
    let (_dir, home) = support::temp_home();
    let (worker, shutdown) = spawn_worker(&home, &hub);
    claim_task(&mut hub, &home).await;

    let reply = context(&home, TASK_ID);
    assert!(reply.local_receipt, "{:?}", reply.outcome);
    assert_eq!(reply.operation, "context");
    assert_eq!(reply.task_id, TASK_ID);
    let context = reply.context.expect("claim-captured context");

    // The three scoped sections carry their deterministic IDs, names, and exact texts.
    assert_eq!(context.hub.id, "hub");
    assert_eq!(context.hub.name, "myrlet");
    assert_eq!(context.hub.prompt.as_deref(), Some(HUB_PROMPT));
    assert_eq!(context.space.id, format!("space:{SPACE_ID}"));
    assert_eq!(context.space.name, SPACE_ID);
    assert_eq!(context.space.prompt.as_deref(), Some(SPACE_PROMPT));
    assert_eq!(context.worker.id, format!("worker:{}", support::WORKER_ID));
    assert_eq!(context.worker.name, support::WORKER_ID);
    assert_eq!(context.worker.prompt.as_deref(), Some(WORKER_PROMPT));

    // The Task section carries the claimed definition and the system-owned paths.
    assert_eq!(context.task.definition.title, "Context fixture");
    assert_eq!(context.task.definition.prompt, TASK_PROMPT);
    assert_eq!(context.task.definition.space_id.as_str(), SPACE_ID);
    assert!(context.task.task_directory.ends_with(TASK_ID));
    let dir = &context.task.task_directory;
    assert_eq!(context.task.result_file, format!("{dir}/result.md"));
    let round_facts = if let Some(progress) = &context.task.progress_file {
        assert_eq!(progress, &format!("{dir}/rounds/1/progress.json"));
        format!("Current Round: 1\nProgress file: {progress}\n")
    } else {
        "Current Round: none\n".to_owned()
    };
    assert_eq!(context.task.runtime_facts, format!("Task directory: {dir}\nRounds directory: {dir}/rounds\n{round_facts}Result file: {dir}/result.md\n"));

    // The Markdown rendering has exactly the four fixed headings in order.
    let markdown = context.to_markdown();
    let positions: Vec<usize> = ["# Hub\n", "\n# Space\n", "\n# Worker\n", "\n# Task\n"]
        .iter()
        .map(|heading| markdown.find(heading).expect(heading))
        .collect();
    assert!(positions.windows(2).all(|pair| pair[0] < pair[1]));
    assert!(markdown.contains(HUB_PROMPT));
    assert!(markdown.contains(SPACE_PROMPT));
    assert!(markdown.contains(WORKER_PROMPT));
    assert!(markdown.contains(TASK_PROMPT));

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn absent_optional_prompts_render_every_section() {
    let mut hub = support::start_with_claim_fixture(
        ExecutorKind::Process,
        ClaimFixture {
            completion_policy: None,
            timeout_seconds: None,
            space_id: SPACE_ID.to_owned(),
            task_prompt: "TASK-200: minimal.".to_owned(),
            ..ClaimFixture::default()
        },
    )
    .await;
    let (_dir, home) = support::temp_home();
    let (worker, shutdown) = spawn_worker(&home, &hub);
    claim_task(&mut hub, &home).await;

    let context = context(&home, TASK_ID).context.expect("context");
    assert!(context.hub.prompt.is_none());
    assert!(context.space.prompt.is_none());
    assert!(context.worker.prompt.is_none());
    let markdown = context.to_markdown();
    for section in [
        "_No Hub Prompt is set for hub._",
        &format!("_No Space Prompt is set for space:{SPACE_ID}._"),
        &format!(
            "_No Worker Prompt is set for worker:{}._",
            support::WORKER_ID
        ),
    ] {
        assert!(markdown.contains(section), "missing {section:?}");
    }
    assert!(markdown.contains("TASK-200: minimal."));

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn context_is_identical_offline_and_after_a_worker_restart() {
    let mut hub = support::start_with_claim_fixture(ExecutorKind::Process, fixture()).await;
    let (_dir, home) = support::temp_home();
    let (worker, shutdown) = spawn_worker(&home, &hub);
    claim_task(&mut hub, &home).await;

    // A claim replay later in the same session does not change the stored snapshot.
    let original = context(&home, TASK_ID);
    let original_context = original.context.clone().expect("context");
    assert_eq!(
        stable_context(&context(&home, TASK_ID).context.expect("context")),
        stable_context(&original_context),
        "repeat reads of the claim-captured input are identical"
    );

    // Stop the Worker, then read again with the Hub unavailable: the record alone answers.
    let socket = home.worker_control_socket();
    support::stop_worker(worker, shutdown).await;
    assert!(
        protocol::send(
            &socket,
            &LocalCommand::Context {
                task_id: TaskId::new(TASK_ID).unwrap(),
            },
        )
        .is_err(),
        "a stopped Worker serves no control socket"
    );

    // Restart with an unreachable Hub: the control socket still serves the reloaded record
    // and never contacts the Hub, so the immutable Context is identical offline.
    let (worker, shutdown) = spawn_worker_at(&home, "http://127.0.0.1:9");
    wait_for_socket(&home).await;
    // Restart recovery observes the ended execution and settles its Round. Wait for that
    // durable transition before reading: an idle Task exposes no current Round Progress path.
    let after_restart = {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        loop {
            let candidate = context(&home, TASK_ID);
            assert!(candidate.local_receipt, "{:?}", candidate.outcome);
            let candidate = candidate.context.expect("context");
            if candidate.task.progress_file.is_none() {
                break candidate;
            }
            assert!(
                tokio::time::Instant::now() < deadline,
                "the ended execution never settled its Round: {}",
                candidate.task.runtime_facts
            );
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    };
    assert_eq!(
        stable_context(&after_restart),
        stable_context(&original_context),
        "the claim-captured input is identical offline after a restart"
    );
    support::stop_worker(worker, shutdown).await;
}

/// The immutable claim-captured input: scoped Prompts, Task definition, and system-owned
/// paths. Runtime facts are intentionally excluded because the open Round (and therefore the
/// Round-local Progress path) legitimately changes as the execution starts and settles.
fn stable_context(context: &protocol::TaskContext) -> protocol::TaskContext {
    let mut stable = context.clone();
    stable.task.progress_file = None;
    stable.task.runtime_facts = String::new();
    stable
}

#[tokio::test(flavor = "multi_thread")]
async fn a_claim_replay_does_not_change_the_stored_snapshot() {
    let fixture = fixture();
    let mut hub = support::start_with_claim_fixture(ExecutorKind::Process, fixture.clone()).await;
    let (_dir, home) = support::temp_home();
    let (worker, shutdown) = spawn_worker(&home, &hub);
    claim_task(&mut hub, &home).await;
    let original = context(&home, TASK_ID).context.expect("context");

    // A replayed wakeup names an already-registered Task; the Worker must ignore it and keep
    // the stored snapshot, even if the Hub's current snapshot text differs. Runtime facts are
    // excluded because the open Round legitimately changes with actual execution.
    hub.send_frame(support::wakeup_frame(TASK_ID));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        stable_context(&context(&home, TASK_ID).context.expect("context")),
        stable_context(&original)
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_unknown_task_id_is_rejected_locally() {
    let hub = support::start().await;
    let (_dir, home) = support::temp_home();
    let (worker, shutdown) = spawn_worker(&home, &hub);
    wait_for_socket(&home).await;

    let reply = context(&home, "9637YQ71EP9E5XFQ");
    assert!(!reply.local_receipt);
    assert!(reply.context.is_none());
    assert!(
        reply.outcome.contains("no locally recorded Task"),
        "{:?}",
        reply.outcome
    );
    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_context_is_rejected_explicitly_and_never_started() {
    // Every scoped Prompt and the Task prompt sit at their individual limits; together they
    // push the serialized Context past the 256 KiB local reply bound.
    let prompt = "x".repeat(protocol::MAX_PROMPT_TEXT_BYTES);
    let mut hub = support::start_with_claim_fixture(
        ExecutorKind::Process,
        ClaimFixture {
            completion_policy: None,
            timeout_seconds: None,
            space_id: SPACE_ID.to_owned(),
            hub_prompt: Some(prompt.clone()),
            space_prompt: Some(prompt.clone()),
            worker_prompt: Some(prompt),
            task_prompt: "t".repeat(protocol::MAX_PROMPT_BYTES),
            ..ClaimFixture::default()
        },
    )
    .await;
    let (_dir, home) = support::temp_home();
    let (worker, shutdown) = spawn_worker(&home, &hub);
    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK_ID));

    // Admission refuses before submitting: the Task reports a zero-round terminated
    // diagnostic, then finishes instead of launching a Harness.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    let mut terminated = None;
    let mut finished = false;
    while tokio::time::Instant::now() < deadline && !finished {
        match tokio::time::timeout(Duration::from_secs(5), hub.next_report()).await {
            Ok(Report::Lifecycle {
                event: protocol::LifecycleEvent::Terminated { diagnostic },
                ..
            }) => terminated = Some(diagnostic),
            Ok(Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }) => finished = true,
            Ok(_) => {}
            Err(_) => break,
        }
    }
    assert!(finished, "the rejected Context converges Finish");
    let reported = terminated.expect("a zero-round terminated report precedes Finish");
    assert!(
        reported.contains("exceeding the") && reported.contains(&MAX_LOCAL_REPLY_BYTES.to_string()),
        "the termination diagnostic names the size and the limit: {reported}"
    );
    let record = support::stored_record(&home, TASK_ID).expect("record");
    let diagnostic = record.submit_error.expect("the start failure is recorded");
    assert!(
        diagnostic.contains("exceeding the")
            && diagnostic.contains(&MAX_LOCAL_REPLY_BYTES.to_string()),
        "the diagnostic names the size and the limit: {diagnostic}"
    );
    assert!(record.execution_ref.is_none(), "no Harness was launched");

    // The control socket refuses the same oversized Context explicitly rather than truncating.
    let reply = context(&home, TASK_ID);
    assert!(!reply.local_receipt);
    assert!(reply.context.is_none());
    assert!(
        reply.outcome.contains("local reply limit"),
        "{:?}",
        reply.outcome
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn every_executor_kind_receives_the_same_minimal_bootstrap_on_its_native_input() {
    for kind in [
        ExecutorKind::Claude,
        ExecutorKind::Codex,
        ExecutorKind::Pi,
        ExecutorKind::Acp,
    ] {
        assert_bootstrap(kind).await;
    }
}

async fn assert_bootstrap(kind: ExecutorKind) {
    let mut hub = support::start_with_claim_fixture(kind, fixture()).await;
    let dir = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(dir.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    let capture = dir.path().join("capture");
    std::fs::create_dir(&capture).expect("capture dir");
    let program = stand_in(kind, dir.path(), &capture);
    let yaml = format!(
        "hub: {}\nslots: 1\nexecutors:\n  - kind: {}\n    path: {}\n",
        hub.url,
        kind.as_str(),
        serde_json::to_string(&program.display().to_string()).expect("path json"),
    );
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");
    let config = WorkerConfig::load(&home.worker_config()).expect("Worker configuration");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(
        hello["payload"]["inventory"]["executors"][0]["kind"],
        json!(kind.as_str())
    );
    let reported = hello.to_string();
    assert!(
        !reported.contains(SPACE_PROMPT),
        "the Space prompt must not enter inventory"
    );
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame(TASK_ID));

    let capture_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !capture.join("prompt").exists() {
        assert!(
            tokio::time::Instant::now() < capture_deadline,
            "{} never received its startup prompt",
            kind.as_str()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // The startup prompt arrives once in the Harness's native stdin frame, never on argv.
    let frame = std::fs::read_to_string(capture.join("prompt")).expect("captured stdin frame");
    let frame: serde_json::Value = serde_json::from_str(&frame).expect("one JSON frame");
    let captured = match kind {
        ExecutorKind::Pi => &frame["message"],
        ExecutorKind::Claude => &frame["message"]["content"],
        ExecutorKind::Codex => &frame["params"]["input"][0]["text"],
        ExecutorKind::Acp => &frame["params"]["prompt"][0]["text"],
        ExecutorKind::Process => unreachable!("only Harness kinds here"),
    }
    .as_str()
    .expect("prompt text in the native frame");
    assert_eq!(captured, expected_bootstrap(TASK_ID));
    let argv = std::fs::read_to_string(capture.join("argv")).expect("captured argv");
    assert!(
        !argv.contains(TASK_ID),
        "{} must not receive the startup prompt on argv",
        kind.as_str()
    );

    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the Worker never reached Finish"
        );
        match hub.next_report().await {
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                task_id,
                ..
            } if task_id == TASK_ID => break,
            _ => {}
        }
    }

    support::stop_worker(worker, shutdown).await;
}

/// Executable stand-in that records its argv and the first prompt frame on stdin. The Codex
/// stand-in first answers `initialize` (id 1) and `thread/start` (id 2); the Pi stand-in
/// skips the `get_state` query.
fn stand_in(kind: ExecutorKind, dir: &Path, capture: &Path) -> PathBuf {
    let path = dir.join("stand-in");
    let capture = capture.display().to_string().replace('\'', "'\\''");
    let handshake = match kind {
        ExecutorKind::Codex => {
            "IFS= read -r line\nprintf '%s\\n' '{\"id\":1,\"result\":{}}'\nIFS= read -r line\n\
             IFS= read -r line\nprintf '%s\\n' '{\"id\":2,\"result\":{\"thread\":{\"id\":\"th\"}}}'\n"
        }
        ExecutorKind::Acp => {
            "IFS= read -r line\nprintf '%s\\n' '{\"id\":1,\"result\":{\"protocolVersion\":1}}'\n\
             IFS= read -r line\nprintf '%s\\n' '{\"id\":2,\"result\":{\"sessionId\":\"s1\"}}'\n"
        }
        // Pi is asked for its state (`get_state`) before the prompt.
        ExecutorKind::Pi => "IFS= read -r line\n",
        _ => "",
    };
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{capture}/argv'\n{handshake}\
         IFS= read -r frame\nprintf '%s' \"$frame\" > '{capture}/prompt.tmp'\n\
         mv '{capture}/prompt.tmp' '{capture}/prompt'\nsleep 1\n"
    );
    std::fs::write(&path, script).expect("write stand-in");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}
