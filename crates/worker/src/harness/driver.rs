//! The per-execution driver task: the single serialized loop over native records, control
//! requests, timers and the execution's exit.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use protocol::{ControlAnswer, ExecutionRef, ExecutionState, TaskId};
use tokio::io::AsyncWriteExt;
use tokio::process::ChildStdin;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::codec::Codec;
use super::state::{Action, Call, Machine, Timer, Written, RESPONSE_BOUND};
use super::{follow, open};
use crate::adapter::runner::{ExecutionPhase, ProcessRunner};
use crate::harness::control::{ControlMsg, NativeLaunch, Opened};
use crate::harness::Harness;

/// Publish the machine's observation only when it changed, so a heartbeat never sees a
/// transient value and an ended execution stops reporting. The watch channel is in memory
/// only; the driver's locked mirror backs the periodic heartbeat sample.
fn publish(machine: &Machine, published: &watch::Sender<Option<ExecutionState>>) {
    let next = machine.execution_state();
    published.send_if_modified(|current| {
        if *current == next {
            false
        } else {
            *current = next;
            true
        }
    });
}

pub(crate) struct Driver {
    /// The latest execution observation, published after every state-changing input.
    pub(super) published: watch::Sender<Option<ExecutionState>>,
    pub(super) task_id: TaskId,
    pub(super) execution_ref: ExecutionRef,
    pub(super) codec: Codec,
    pub(super) stdin: Option<ChildStdin>,
    pub(super) lines: mpsc::Receiver<Vec<u8>>,
    pub(super) phase: watch::Receiver<ExecutionPhase>,
    pub(super) runner: ProcessRunner,
    machine: Machine,
    replies: HashMap<Call, oneshot::Sender<ControlAnswer>>,
    timers: Vec<(Instant, Timer)>,
    next_call: Call,
    terminating: bool,
    /// The stdout follower stopped; no native record can arrive any more.
    blind: bool,
    /// Bound for one stdin write: the open bound while the Harness may still be booting
    /// (the startup prompt can exceed the pipe buffer), then the response bound.
    write_bound: Duration,
}

pub(crate) async fn run(
    launch: NativeLaunch,
    mut commands: mpsc::Receiver<ControlMsg>,
    opened: oneshot::Sender<Opened>,
    published: watch::Sender<Option<ExecutionState>>,
) {
    let NativeLaunch {
        harness,
        task_dir,
        model,
        startup_prompt,
        events_path,
        start_offset,
        ..
    } = &launch;
    let harness = *harness;
    let task_dir = task_dir.clone();
    let model = model.clone();
    let startup_prompt = startup_prompt.clone();
    let lines = follow::follow(events_path.clone(), *start_offset);
    let mut driver = Driver::new(launch, published, lines);
    if let Err(failure) = open_session(
        &mut driver,
        harness,
        &task_dir,
        model.as_deref(),
        startup_prompt,
    )
    .await
    {
        let terminated = open::end_unopened(&mut driver, &failure).await;
        let _ = opened.send(Opened::Failed {
            diagnostic: failure.diagnostic(),
            terminated,
        });
        return;
    }
    driver.write_bound = RESPONSE_BOUND;
    // The first real observation is available as soon as the startup prompt was handed over.
    publish(&driver.machine, &driver.published);
    let _ = opened.send(Opened::Ready);
    driver.serve(&mut commands).await;
}

impl Driver {
    /// The one driver for `launch`, following `lines` from its socket list.
    fn new(
        launch: NativeLaunch,
        published: watch::Sender<Option<ExecutionState>>,
        lines: mpsc::Receiver<Vec<u8>>,
    ) -> Self {
        Self {
            published,
            task_id: launch.task_id,
            execution_ref: launch.execution_ref,
            codec: (launch.harness.events.codec)(),
            stdin: Some(launch.stdin),
            lines,
            phase: launch.phase,
            runner: launch.runner,
            machine: Machine::new(launch.harness.profile, launch.completion_policy),
            replies: HashMap::new(),
            timers: Vec::new(),
            next_call: 0,
            terminating: false,
            blind: false,
            write_bound: open::OPEN_BOUND,
        }
    }
}

/// Open the native Session and hand over the startup prompt.
async fn open_session(
    driver: &mut Driver,
    harness: Harness,
    task_dir: &std::path::Path,
    model: Option<&str>,
    startup_prompt: String,
) -> Result<(), open::OpenFailure> {
    match harness.launch.handshake {
        crate::harness::Handshake::None => {}
        // Codex opens its thread through the App Server handshake.
        crate::harness::Handshake::AppServer => open::codex(driver, task_dir, model).await?,
        // The run record's Session ID and model come from Pi's `get_state` reply.
        crate::harness::Handshake::QueryState => {
            if !driver
                .write(&crate::harness::pi::codec::Codec::get_state())
                .await
            {
                return Err(open::OpenFailure::Undelivered);
            }
        }
    }
    let actions = driver.machine.start(startup_prompt);
    driver.perform(actions).await;
    if driver.stdin.is_none() {
        // A failed write closes the control channel: the prompt was never handed over.
        return Err(open::OpenFailure::Undelivered);
    }
    Ok(())
}

impl Driver {
    async fn serve(&mut self, commands: &mut mpsc::Receiver<ControlMsg>) {
        loop {
            let next_timer = self.timers.iter().map(|(at, _)| *at).min();
            tokio::select! {
                biased;
                _ = stopped(&mut self.phase) => {
                    let actions = self.machine.exited();
                    self.perform(actions).await;
                    return;
                }
                record = self.lines.recv(), if !self.blind => match record {
                    Some(record) => self.on_record(&record).await,
                    None => self.on_follower_lost().await,
                },
                Some(message) = commands.recv() => {
                    self.next_call += 1;
                    let call = self.next_call;
                    self.replies.insert(call, message.reply);
                    let actions = self.machine.control(call, &message.request);
                    self.perform(actions).await;
                }
                () = sleep_until(next_timer), if next_timer.is_some() => self.fire_timers().await,
            }
        }
    }

    /// The stdout follower ended; no native record can arrive any more.
    ///
    /// Pi RPC and the App Server never exit by themselves: without their records nothing can
    /// settle or close the execution, so end it. Admission and observation are gated first:
    /// the control channel can no longer be reconciled, so no further native work may be
    /// accepted and no usable idle may be advertised while termination converges. Termination
    /// itself stays the ordinary bounded ProcessRunner cancel path.
    async fn on_follower_lost(&mut self) {
        tracing::warn!(task = %self.task_id, "native stdout is no longer followed; ending the execution");
        self.blind = true;
        let actions = self.machine.control_lost();
        self.perform(actions).await;
        self.terminate();
    }

    pub(super) async fn on_record(&mut self, record: &[u8]) {
        let decoded = self.codec.decode(record);
        let mut reply_lost = false;
        for reply in decoded.replies {
            // A broken pipe also surfaces as the execution ending; a failed reply means the
            // native control channel is gone, so the execution is no longer usable.
            if !self.write(&reply).await {
                reply_lost = self.stdin.is_none();
            }
        }
        if reply_lost {
            let actions = self.machine.control_lost();
            self.perform(actions).await;
        }
        for event in decoded.events {
            let actions = self.machine.native(event);
            self.perform(actions).await;
        }
    }

    async fn fire_timers(&mut self) {
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = self.timers.drain(..).partition(|(at, _)| *at <= now);
        self.timers = later;
        for (_, timer) in due {
            let actions = self.machine.timer(timer);
            self.perform(actions).await;
        }
    }

    /// Perform actions in order, feeding write results back into the machine.
    async fn perform(&mut self, actions: Vec<Action>) {
        let mut queue: VecDeque<Action> = actions.into();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Native { op, command } => {
                    let result = match self.codec.encode(op, &command) {
                        None => Written::NoActiveTurn,
                        Some(bytes) if self.write(&bytes).await => Written::Ok,
                        Some(_) => Written::Failed,
                    };
                    queue.extend(self.machine.written(op, result));
                }
                Action::CloseStdin => {
                    // Dropping the pipe is EOF: the Harness's orderly shutdown request.
                    self.stdin = None;
                }
                Action::Terminate => self.terminate(),
                Action::Reply { call, answer } => {
                    if let Some(reply) = self.replies.remove(&call) {
                        // A waiting caller may sample the driver as soon as the reply wakes
                        // it. Never expose the previous turn's idle state after accepting input.
                        publish(&self.machine, &self.published);
                        let _ = reply.send(answer);
                    }
                }
                Action::Arm { timer, after } => self.timers.push((Instant::now() + after, timer)),
            }
        }
        publish(&self.machine, &self.published);
    }

    /// Write one framed record within the response bound.
    ///
    /// A failed or timed-out write may have left a partial record in the pipe, so the
    /// control channel is closed rather than risk corrupting later records; the Harness
    /// sees EOF and the execution ends through the ordinary path.
    pub(super) async fn write(&mut self, bytes: &[u8]) -> bool {
        let Some(stdin) = self.stdin.as_mut() else {
            return false;
        };
        let written = tokio::time::timeout(self.write_bound, async {
            stdin.write_all(bytes).await?;
            stdin.flush().await
        })
        .await;
        let ok = matches!(written, Ok(Ok(())));
        if !ok {
            tracing::warn!(task = %self.task_id, "native control write failed; closing the control channel");
            self.stdin = None;
        }
        ok
    }

    /// End the owned execution through the runner's ordinary cancel path, once.
    fn terminate(&mut self) {
        if std::mem::replace(&mut self.terminating, true) {
            return;
        }
        let runner = self.runner.clone();
        let execution_ref = self.execution_ref.clone();
        let task_id = self.task_id.clone();
        tokio::spawn(async move {
            let state = runner.cancel(&execution_ref).await;
            tracing::info!(task = %task_id, ?state, "closing Harness execution terminated");
        });
    }
}

/// Resolves once the execution is no longer running (or its watcher is gone).
pub(super) async fn stopped(phase: &mut watch::Receiver<ExecutionPhase>) {
    let _ = phase
        .wait_for(|phase| *phase != ExecutionPhase::Running)
        .await;
}

async fn sleep_until(at: Option<Instant>) {
    match at {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;

    use protocol::{CompletionPolicy, ExecutionRef, ExecutionState, TaskId};
    use tokio::sync::{mpsc, oneshot, watch};

    use crate::adapter::runner::{ExecutionPhase, ProcessRunner};
    use crate::adapter::{SpawnSpec, StdinMode};
    use crate::harness::control::{NativeLaunch, Opened, Registry};
    use crate::harness::driver::Driver;
    use crate::harness::HarnessKind;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_stdout_follower_ends_the_execution() {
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
        let task_id = TaskId::new("task_blind");
        let spawned = runner.spawn("sh", &task_id, spec, on_exit).unwrap();
        let execution_ref: ExecutionRef = spawned.execution_ref.clone();
        let registry = Arc::new(Registry::default());
        // The follower cannot open its file, so no native record will ever arrive.
        let opened = registry.start(NativeLaunch {
            harness: HarnessKind::Claude.harness(),
            task_id,
            execution_ref: execution_ref.clone(),
            stdin: spawned.control_stdin.unwrap(),
            phase: spawned.phase,
            events_path: dir.join("missing.jsonl"),
            start_offset: 0,
            startup_prompt: "go".into(),
            model: None,
            completion_policy: CompletionPolicy::Auto,
            task_dir: dir.clone(),
            runner,
        });
        assert_eq!(opened.await.unwrap(), Opened::Ready);
        let ended = tokio::time::timeout(std::time::Duration::from_secs(15), exited.recv())
            .await
            .expect("a blind driver ends its execution")
            .unwrap();
        assert_eq!(ended.execution_ref, execution_ref);
    }

    /// Once the stdout follower is lost, admission closes deterministically before any process
    /// termination: the driver publishes `closing` while the execution is still live, rejects a
    /// fresh Append with `Closing`, never advertises idle, and never writes the append natively.
    // Run admission on the current thread. The spawned termination task cannot race
    // these synchronous transitions, and gets to run as soon as we await the exit.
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
        let task_id = TaskId::new("task_blind_admission");
        let spawned = runner.spawn("sh", &task_id, spec, on_exit).unwrap();
        let execution_ref: ExecutionRef = spawned.execution_ref.clone();
        let (state_tx, published) = watch::channel(Some(ExecutionState::Running));
        let (_records_tx, lines) = mpsc::channel(1);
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
        };
        let mut driver = Driver::new(launch, state_tx.clone(), lines);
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

        // The pre-termination window: Closing is published, the process is still running, and
        // no usable idle was ever published.
        assert_eq!(
            *published.borrow(),
            Some(ExecutionState::Closing),
            "follower loss publishes Closing, never Idle"
        );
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
                delivery: None,
            },
        );
        // Simulate the driver's reply delivery for this call so the answer is observable.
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
}
