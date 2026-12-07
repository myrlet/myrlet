//! The per-execution driver task: the single serialized loop over native records, control
//! requests, timers and the execution's exit.

use std::collections::{HashMap, VecDeque};
use std::time::Duration;

use myrlet_protocol::{ControlAnswer, ExecutionRef, TaskId};
use tokio::io::AsyncWriteExt;
use tokio::process::ChildStdin;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::codec::Codec;
use super::pi::PiCodec;
use super::state::{Action, Call, Machine, Timer, Written, RESPONSE_BOUND};
use super::{follow, now_ms, open, ControlMsg, NativeLaunch, Opened};
use crate::adapter::harness::HarnessKind;
use crate::adapter::runner::{ExecutionPhase, ProcessRunner};

pub(super) struct Driver {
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

pub(super) async fn run(
    launch: NativeLaunch,
    mut commands: mpsc::Receiver<ControlMsg>,
    opened: oneshot::Sender<Opened>,
) {
    let NativeLaunch {
        kind,
        task_id,
        execution_ref,
        stdin,
        phase,
        events_path,
        start_offset,
        startup_prompt,
        resume_thread,
        model,
        task_dir,
        runner,
    } = launch;
    let codec = match kind {
        HarnessKind::Pi => Codec::Pi(Default::default()),
        HarnessKind::Claude => Codec::Claude(Default::default()),
        HarnessKind::Codex => Codec::Codex(Default::default()),
    };
    let mut driver = Driver {
        task_id,
        execution_ref,
        codec,
        stdin: Some(stdin),
        lines: follow::follow(events_path, start_offset),
        phase,
        runner,
        machine: Machine::new(kind.profile()),
        replies: HashMap::new(),
        timers: Vec::new(),
        next_call: 0,
        terminating: false,
        blind: false,
        write_bound: open::OPEN_BOUND,
    };
    if let Err(failure) = open_session(
        &mut driver,
        kind,
        resume_thread.as_deref(),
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
    let _ = opened.send(Opened::Ready);
    driver.serve(&mut commands).await;
}

/// Open the native Session and hand over the startup prompt.
async fn open_session(
    driver: &mut Driver,
    kind: HarnessKind,
    restore: Option<&str>,
    task_dir: &std::path::Path,
    model: Option<&str>,
    startup_prompt: String,
) -> Result<(), open::OpenFailure> {
    match kind {
        HarnessKind::Codex => open::codex(driver, restore, task_dir, model).await?,
        // The run record's Session ID and model come from Pi's `get_state` reply.
        HarnessKind::Pi if !driver.write(&PiCodec::get_state()).await => {
            return Err(open::OpenFailure::Undelivered)
        }
        _ => {}
    }
    let actions = driver.machine.start(startup_prompt);
    driver.perform(actions).await;
    if driver.stdin.is_none() {
        // A failed write closes the control channel: the prompt was never handed over.
        return Err(open::OpenFailure::Undelivered);
    }
    if kind == HarnessKind::Claude && restore.is_some() {
        open::claude_restored(driver).await?;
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
                    let actions = self.machine.exited(now_ms());
                    self.perform(actions).await;
                    return;
                }
                record = self.lines.recv(), if !self.blind => match record {
                    Some(record) => self.on_record(&record).await,
                    None => {
                        // Pi RPC and the App Server never exit by themselves: without their
                        // records nothing can settle or close the execution, so end it.
                        tracing::warn!(task = %self.task_id, "native stdout is no longer followed; ending the execution");
                        self.blind = true;
                        self.terminate();
                    }
                },
                Some(message) = commands.recv() => {
                    self.next_call += 1;
                    let call = self.next_call;
                    self.replies.insert(call, message.reply);
                    let actions = self.machine.control(call, &message.request, now_ms());
                    self.perform(actions).await;
                }
                () = sleep_until(next_timer), if next_timer.is_some() => self.fire_timers().await,
            }
        }
    }

    pub(super) async fn on_record(&mut self, record: &[u8]) {
        let decoded = self.codec.decode(record);
        for reply in decoded.replies {
            // Best effort: a broken pipe also surfaces as the execution ending.
            let _ = self.write(&reply).await;
        }
        for event in decoded.events {
            let actions = self.machine.native(event, now_ms());
            self.perform(actions).await;
        }
    }

    async fn fire_timers(&mut self) {
        let now = Instant::now();
        let (due, later): (Vec<_>, Vec<_>) = self.timers.drain(..).partition(|(at, _)| *at <= now);
        self.timers = later;
        for (_, timer) in due {
            let actions = self.machine.timer(timer, now_ms());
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
                    queue.extend(self.machine.written(op, result, now_ms()));
                }
                Action::CloseStdin => {
                    // Dropping the pipe is EOF: the Harness's orderly shutdown request.
                    self.stdin = None;
                }
                Action::Terminate => self.terminate(),
                Action::Reply { call, answer } => {
                    if let Some(reply) = self.replies.remove(&call) {
                        let _ = reply.send(answer);
                    }
                }
                Action::Arm { timer, after } => self.timers.push((Instant::now() + after, timer)),
            }
        }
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

    use myrlet_protocol::{ExecutionRef, TaskId};
    use tokio::sync::mpsc;

    use super::super::{NativeLaunch, Opened, Registry};
    use crate::adapter::harness::HarnessKind;
    use crate::adapter::runner::ProcessRunner;
    use crate::adapter::{SpawnSpec, StdinMode};

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_stopped_stdout_follower_ends_the_execution() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("task");
        myrlet_protocol::ensure_private_dir(&dir).unwrap();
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
            kind: HarnessKind::Claude,
            task_id,
            execution_ref: execution_ref.clone(),
            stdin: spawned.control_stdin.unwrap(),
            phase: spawned.phase,
            events_path: dir.join("missing.jsonl"),
            start_offset: 0,
            startup_prompt: "go".into(),
            resume_thread: None,
            model: None,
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
}
