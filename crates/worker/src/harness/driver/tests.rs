use std::path::Path;
use std::sync::Arc;

use protocol::{CompletionPolicy, ExecutionRef, LifecycleEvent, TaskId};
use tokio::sync::{mpsc, oneshot, watch};

use crate::adapter::runner::{ExecutionPhase, ProcessRunner};
use crate::adapter::{SpawnSpec, StdinMode};
use crate::harness::control::{NativeLaunch, Opened, Registry};
use crate::harness::driver::Driver;
use crate::harness::{HarnessKind, RoundSignal};

async fn sleeping_execution() -> (
    tempfile::TempDir,
    NativeLaunch,
    mpsc::Receiver<crate::adapter::HandlingEnded>,
) {
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("task");
    protocol::ensure_private_dir(&dir).unwrap();
    let runner = ProcessRunner::new();
    let (on_exit, exited) = mpsc::channel(1);
    let args = ["-c".to_owned(), "exec sleep 30".to_owned()];
    let spec = SpawnSpec {
        program: Path::new("/bin/sh"),
        args: &args,
        stdin: StdinMode::Control,
        current_dir: Some(&dir),
        stdout_path: &dir.join("events.jsonl"),
        stderr_path: &dir.join("stderr.log"),
        timeout: None,
        hub_url: None,
        hub_ca_file: None,
    };
    let task_id = TaskId::new("BBBB000000000001").unwrap();
    let spawned = runner.spawn("sh", &task_id, spec, on_exit).await.unwrap();
    let execution_ref: ExecutionRef = spawned.execution_ref.clone();
    let launch = NativeLaunch {
        harness: HarnessKind::Claude.harness(),
        task_id,
        execution_ref,
        stdin: spawned.control_stdin.unwrap(),
        phase: spawned.phase,
        events_path: dir.join("missing.jsonl"),
        start_offset: 0,
        startup_prompt: "go".into(),
        model: None,
        completion_policy: CompletionPolicy::Auto,
        task_dir: dir.clone(),
        runner,
        lifecycle: None,
        activity_boundaries: None,
    };
    (temp, launch, exited)
}

#[tokio::test]
async fn replay_honors_termination_without_waiting_for_a_live_record() {
    let (_home, launch, mut exited) = sleeping_execution().await;
    let (published, _) = watch::channel(None);
    let (_, lines) = mpsc::channel(1);
    let mut driver = Driver::new(launch, published, lines);
    driver.perform_replay(vec![super::Action::Terminate]).await;
    let ended = tokio::time::timeout(std::time::Duration::from_secs(15), exited.recv())
        .await
        .expect("replayed termination ends the execution")
        .unwrap();
    assert_eq!(ended.execution_ref, driver.execution_ref);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_stopped_stdout_follower_ends_the_execution() {
    let (_home, launch, mut exited) = sleeping_execution().await;
    let execution_ref = launch.execution_ref.clone();
    let registry = Arc::new(Registry::default());
    // The follower cannot open its file, so no native record will ever arrive.
    let (opened, _driver) = registry.start(launch);
    assert_eq!(opened.await.unwrap(), Opened::Ready);
    let ended = tokio::time::timeout(std::time::Duration::from_secs(15), exited.recv())
        .await
        .expect("a blind driver ends its execution")
        .unwrap();
    assert_eq!(ended.execution_ref, execution_ref);
}

/// Once the stdout follower is lost, admission closes deterministically before any process
/// termination: the driver publishes no usable control, rejects a fresh Append with
/// `Closing`, settles no Round from the uncertainty, and never writes the append natively.
#[tokio::test]
async fn a_lost_stdout_follower_gates_admission_before_termination() {
    use protocol::{ControlOperation, ControlOutcome, ControlReason, TaskControlPayload};

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("task");
    protocol::ensure_private_dir(&dir).unwrap();
    let runner = ProcessRunner::new();
    let (on_exit, mut exited) = mpsc::channel(1);
    // Stay alive on EOF until the driver requests termination.
    let args = [
        "-c".to_owned(),
        "while IFS= read -r line; do printf '%s\\n' \"$line\" >> stdin.log; done; exec sleep 60"
            .to_owned(),
    ];
    let spec = SpawnSpec {
        program: Path::new("/bin/sh"),
        args: &args,
        stdin: StdinMode::Control,
        current_dir: Some(&dir),
        stdout_path: &dir.join("events.jsonl"),
        stderr_path: &dir.join("stderr.log"),
        timeout: None,
        hub_url: None,
        hub_ca_file: None,
    };
    let task_id = TaskId::new("BBBB000000000002").unwrap();
    let spawned = runner.spawn("sh", &task_id, spec, on_exit).await.unwrap();
    let execution_ref: ExecutionRef = spawned.execution_ref.clone();
    let (control_tx, published) = watch::channel(Some(true));
    let (_records_tx, lines) = mpsc::channel(1);
    let (lifecycle_tx, mut lifecycle) = mpsc::unbounded_channel::<RoundSignal>();
    let launch = NativeLaunch {
        harness: HarnessKind::Claude.harness(),
        task_id: task_id.clone(),
        execution_ref: execution_ref.clone(),
        stdin: spawned.control_stdin.unwrap(),
        phase: spawned.phase.clone(),
        events_path: dir.join("events.jsonl"),
        start_offset: 0,
        startup_prompt: "go".into(),
        model: None,
        completion_policy: CompletionPolicy::Manual,
        task_dir: dir.clone(),
        runner,
        lifecycle: Some(lifecycle_tx),
        activity_boundaries: None,
    };
    let mut driver = Driver::new(launch, control_tx.clone(), lines);
    // Hand over the startup prompt exactly as `open_session` does, then observe the loss.
    let actions = driver.machine.start("go".into());
    driver.perform(actions).await;
    let log = dir.join("stdin.log");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !std::fs::read_to_string(&log).is_ok_and(|text| text.contains("go")) {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("the live process recorded its startup input");
    driver.on_follower_lost().await;
    assert!(
        lifecycle.try_recv().is_err(),
        "follower loss settles no Round"
    );

    // The pre-termination window: control is unavailable, the process is still running.
    assert_eq!(*published.borrow(), Some(false));
    assert_eq!(*driver.phase.borrow(), ExecutionPhase::Running);

    // A fresh Append is rejected with Closing through the same admission path the driver
    // serves, before any native write.
    driver.next_call += 1;
    let call = driver.next_call;
    let actions = driver.machine.control(
        call,
        &TaskControlPayload {
            task_id,
            request_id: "after_follower_loss".into(),
            operation: ControlOperation::Append,
            message: Some("must not be accepted".into()),
            after_round: None,
        },
    );
    let (reply_tx, reply_rx) = oneshot::channel();
    driver.replies.insert(call, reply_tx);
    driver.perform(actions).await;
    let answer = reply_rx.await.expect("the append is answered");
    assert_eq!(
        (answer.outcome, answer.reason),
        (ControlOutcome::Rejected, Some(ControlReason::Closing)),
        "lost stdout rejects native work before termination"
    );
    assert_eq!(
        *driver.phase.borrow(),
        ExecutionPhase::Running,
        "the rejection happened while the execution was still live"
    );
    let ended = tokio::time::timeout(std::time::Duration::from_secs(15), exited.recv())
        .await
        .expect("the execution terminates")
        .expect("the runner observed group exit");
    assert_eq!(ended.execution_ref, execution_ref);
    assert_eq!(*driver.phase.borrow(), ExecutionPhase::Ended);
    let stdin = std::fs::read_to_string(log).unwrap();
    assert!(!stdin.contains("must not be accepted"), "{stdin:?}");
}

/// A driver emits a `Begin` before the evidence record and a `Settle` after the draining
/// record, each pinned to the exact observed bytes, and does not continue until the
/// runtime confirms each event is durable.
#[tokio::test]
async fn lifecycle_signals_carry_exact_offsets_and_await_persistence() {
    use crate::harness::state::{Native, Span};

    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path().join("task");
    protocol::ensure_private_dir(&dir).unwrap();
    let runner = ProcessRunner::new();
    let (on_exit, mut exited) = mpsc::channel(1);
    let args = ["-c".to_owned(), "exec sleep 30".to_owned()];
    let spec = SpawnSpec {
        program: Path::new("/bin/sh"),
        args: &args,
        stdin: StdinMode::Control,
        current_dir: Some(&dir),
        stdout_path: &dir.join("events.jsonl"),
        stderr_path: &dir.join("stderr.log"),
        timeout: None,
        hub_url: None,
        hub_ca_file: None,
    };
    let task_id = TaskId::new("BBBB000000000003").unwrap();
    let spawned = runner.spawn("sh", &task_id, spec, on_exit).await.unwrap();
    let (control_tx, _published) = watch::channel(Some(true));
    let (_records_tx, lines) = mpsc::channel(1);
    let (lifecycle_tx, mut lifecycle) = mpsc::unbounded_channel::<RoundSignal>();
    let launch = NativeLaunch {
        harness: HarnessKind::Pi.harness(),
        task_id,
        execution_ref: spawned.execution_ref.clone(),
        stdin: spawned.control_stdin.unwrap(),
        phase: spawned.phase,
        events_path: dir.join("events.jsonl"),
        start_offset: 0,
        startup_prompt: "go".into(),
        model: None,
        completion_policy: CompletionPolicy::Manual,
        task_dir: dir.clone(),
        runner,
        lifecycle: Some(lifecycle_tx),
        activity_boundaries: None,
    };
    let mut driver = Driver::new(launch, control_tx, lines);
    // Open the execution exactly as `open_session` does, so a manual settlement can
    // reach genuine idle.
    let start = driver.machine.start("go".into());
    driver.perform(start).await;

    driver.machine.observe(Span { start: 0, end: 12 });
    let begin = driver.machine.native(Native::TurnStarted);
    let perform = driver.perform(begin);
    let received = async {
        let signal = lifecycle.recv().await.expect("a Begin is emitted");
        assert!(matches!(
            signal.event,
            LifecycleEvent::Begin {
                round_number: 1,
                ..
            }
        ));
        // Confirm durability; the driver only proceeds after this.
        signal.persisted.send(()).unwrap();
    };
    tokio::join!(perform, received);

    driver.machine.observe(Span { start: 12, end: 40 });
    let settle = driver
        .machine
        .native(Native::Settled { interrupted: false });
    let perform = driver.perform(settle);
    let received = async {
        let signal = lifecycle.recv().await.expect("a Settle is emitted");
        assert!(matches!(
            signal.event,
            LifecycleEvent::Settle {
                round_number: 1,
                ..
            }
        ));
        // Dropping the confirmation models a runtime that never confirmed durability.
        drop(signal.persisted);
    };
    tokio::join!(perform, received);
    assert!(
        driver.persistence_lost,
        "an unconfirmed lifecycle event stops further admission"
    );
    tokio::time::timeout(std::time::Duration::from_secs(15), exited.recv())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn lifecycle_signals_carry_boundary_checkpoints() {
    use crate::harness::follow::Record;

    let (_home, mut launch, mut exited) = sleeping_execution().await;
    launch.harness = HarnessKind::Pi.harness();
    launch.completion_policy = CompletionPolicy::Manual;
    let (lifecycle_tx, mut lifecycle) = mpsc::unbounded_channel::<RoundSignal>();
    launch.lifecycle = Some(lifecycle_tx);
    let (published, _) = watch::channel(Some(true));
    let (_records, lines) = mpsc::channel(1);
    let mut driver = Driver::new(launch, published, lines);
    let start = driver.machine.start("go".into());
    driver.perform(start).await;

    let begin_bytes = b"{\"type\":\"agent_start\"}\n";
    let begin_end = begin_bytes.len() as u64;
    let begin_record = Record {
        start: 0,
        end: begin_end,
        bytes: Some(begin_bytes.to_vec()),
    };
    let perform = driver.on_record(&begin_record);
    let received = async {
        let signal = lifecycle.recv().await.expect("a Begin is emitted");
        let checkpoint = signal.checkpoint.expect("Begin carries a checkpoint");
        assert_eq!(checkpoint.offset(), 0);
        assert!(serde_json::to_vec(&checkpoint).unwrap().len() < 256);
        signal.persisted.send(()).unwrap();
    };
    tokio::join!(perform, received);

    let settle_bytes = b"{\"type\":\"agent_settled\"}\n";
    let settle_end = begin_end + settle_bytes.len() as u64;
    let settle_record = Record {
        start: begin_end,
        end: settle_end,
        bytes: Some(settle_bytes.to_vec()),
    };
    let perform = driver.on_record(&settle_record);
    let received = async {
        let signal = lifecycle.recv().await.expect("a Settle is emitted");
        let checkpoint = signal.checkpoint.expect("Settle carries a checkpoint");
        assert_eq!(checkpoint.offset(), settle_end);
        assert!(serde_json::to_vec(&checkpoint).unwrap().len() < 256);
        signal.persisted.send(()).unwrap();
    };
    tokio::join!(perform, received);

    driver.runner.cancel(&driver.execution_ref).await;
    tokio::time::timeout(std::time::Duration::from_secs(15), exited.recv())
        .await
        .unwrap()
        .unwrap();
}

#[tokio::test]
async fn replay_checkpoint_loss_stays_unavailable_and_terminates_without_live_input() {
    use crate::harness::state::Native;
    let (_home, mut launch, mut exited) = sleeping_execution().await;
    launch.completion_policy = CompletionPolicy::Manual;
    let (tx, mut rx) = mpsc::unbounded_channel();
    launch.lifecycle = Some(tx);
    let (published, availability) = watch::channel(None);
    let (_tx, lines) = mpsc::channel(1);
    let mut driver = Driver::new(launch, published, lines);
    let _ = driver.machine.start("go".into());
    let begin = driver.machine.native(Native::TurnStarted);
    let dropped = async { drop(rx.recv().await.unwrap().persisted) };
    tokio::join!(driver.perform_replay(begin), dropped);
    // Recovery always runs resume_drain, even if it produces no actions. Later live
    // input must not republish control either, even when there is no new checkpoint.
    let drain = driver.machine.resume_drain();
    driver.perform_replay(drain).await;
    let after_replay = *availability.borrow();
    driver.perform(Vec::new()).await;
    let after_live = *availability.borrow();
    if !driver.terminating {
        driver.runner.cancel(&driver.execution_ref).await;
    }
    let ended = tokio::time::timeout(std::time::Duration::from_secs(15), exited.recv())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ended.execution_ref, driver.execution_ref);
    assert_eq!((after_replay, after_live), (None, None));
    assert!(driver.persistence_lost && driver.terminating && driver.stdin.is_none());
    assert!(
        rx.try_recv().is_err(),
        "loss alone cannot manufacture settlement"
    );
}

#[tokio::test]
async fn busy_stdout_cannot_starve_an_expired_response_timer() {
    use crate::harness::follow::Record;
    use crate::harness::state::{Action, Timer};
    use tokio::time::{Duration, Instant};

    let (_home, mut launch, mut exited) = sleeping_execution().await;
    launch.harness = HarnessKind::Codex.harness();
    let (lifecycle, mut checkpoint) = mpsc::unbounded_channel();
    launch.lifecycle = Some(lifecycle);
    let (published, _) = watch::channel(None);
    let (tx, lines) = mpsc::channel(4);
    let (_commands, mut commands) = mpsc::channel(1);
    let mut driver = Driver::new(launch, published, lines);
    let crate::harness::codec::Codec::Codex(codec) = &mut driver.codec else {
        unreachable!()
    };
    codec.opened(&serde_json::json!({"thread":{"id":"th"}}));
    let start = driver.machine.start("go".into());
    let [Action::Native { op, .. }] = start.as_slice() else {
        panic!("expected prompt")
    };
    let op = *op;
    driver.perform(start).await;
    driver.timers[0].0 = Instant::now() - Duration::from_secs(1);
    // All reads are ready. Stop at the first durable boundary; a timeout that
    // only fires once the follower queue empties would still be pending here.
    let mut start = 0;
    for bytes in ["{}", "{}", r#"{"id":1,"result":{"turn":{"id":"t"}}}"#] {
        let end = start + bytes.len() as u64 + 1;
        tx.try_send(Record {
            start,
            end,
            bytes: Some(bytes.as_bytes().to_vec()),
        })
        .unwrap();
        start = end;
    }
    let signal = tokio::select! {
        biased;
        _ = driver.serve(&mut commands) => panic!("unexpected exit"),
        signal = checkpoint.recv() => signal.unwrap(),
    };
    driver.runner.cancel(&driver.execution_ref).await;
    exited.recv().await.unwrap();
    assert!(matches!(
        signal.event,
        LifecycleEvent::Begin {
            round_number: 1,
            ..
        }
    ));
    assert!(driver
        .timers
        .iter()
        .any(|(_, timer)| *timer == Timer::Reconcile(op)));
}
