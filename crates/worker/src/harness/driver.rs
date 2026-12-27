//! The per-execution driver task: the single serialized loop over native records, control
//! requests, timers and the execution's exit.
//!
//! Native bytes are the only source of truth for Round boundaries: each decoded record is
//! applied with its exact `events.jsonl` interval, so a Round begins before the record that
//! proves work and settles after the record that drains it. Every emitted lifecycle signal is
//! handed to the runtime and awaited boundedly before the caller's answer is released.

use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use protocol::{CompletionPolicy, ControlAnswer, ExecutionRef, LifecycleEvent, TaskId};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::codec::Codec;
use super::follow::Record;
use super::state::{Action, Call, Machine, Span, Timer, Written, RESPONSE_BOUND};
use super::{follow, open, RoundSignal};
use crate::activity::tail::RoundBoundaryStore;
use crate::adapter::runner::{ExecutionPhase, ProcessRunner};
use crate::harness::control::{ControlMsg, NativeLaunch, NativeResume, Opened};
use crate::harness::Harness;
use crate::shim::ControlInput;

/// A lost checkpoint confirmation ends native control without acknowledging the caller.
const PERSIST_BOUND: Duration = Duration::from_secs(5);

/// Publish the machine's control availability only when it changed, so a heartbeat never sees
/// a transient value and an ended execution stops reporting.
fn publish(machine: &Machine, published: &watch::Sender<Option<bool>>) {
    let next = machine.control_available();
    published.send_if_modified(|current| {
        if *current == Some(next) {
            false
        } else {
            *current = Some(next);
            true
        }
    });
}

pub(crate) struct Driver {
    /// The latest control availability, published after every state-changing input.
    pub(super) published: watch::Sender<Option<bool>>,
    pub(super) task_id: TaskId,
    pub(super) execution_ref: ExecutionRef,
    pub(super) codec: Codec,
    pub(super) stdin: Option<ControlInput>,
    pub(super) lines: mpsc::Receiver<Record>,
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
    /// Where lifecycle signals go; absent when no runtime reports Rounds.
    lifecycle: Option<mpsc::UnboundedSender<RoundSignal>>,
    /// One-way immutable Round boundaries for Activity provenance.
    activity_boundaries: Option<Arc<RoundBoundaryStore>>,
    /// Set once a persistence confirmation was lost: the driver stops accepting native work.
    persistence_lost: bool,
    /// Native facts to attach to the next Settle signal.
    pending_facts: Option<crate::harness::RoundFacts>,
}

pub(crate) async fn run(
    launch: NativeLaunch,
    mut commands: mpsc::Receiver<ControlMsg>,
    opened: oneshot::Sender<Opened>,
    published: watch::Sender<Option<bool>>,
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
    let lines = follow::follow(events_path.clone(), *start_offset, launch.phase.clone());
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
        let start_failure = failure.is_start_failure();
        let terminated = open::end_unopened(&mut driver, &failure).await;
        let _ = opened.send(Opened::Failed {
            diagnostic: failure.diagnostic(),
            terminated,
            start_failure,
        });
        return;
    }
    driver.write_bound = RESPONSE_BOUND;
    // The native Session is open and usable; publishing `true` here is not execution evidence
    // and opens no Round.
    publish(&driver.machine, &driver.published);
    let _ = opened.send(Opened::Ready);
    driver.serve(&mut commands).await;
}

/// Drive one execution rebuilt from a surviving shim: replay the durable open-boundary's
/// native records, then continue live observation and control.
pub(crate) async fn run_recovered(
    resume: NativeResume,
    mut commands: mpsc::Receiver<ControlMsg>,
    published: watch::Sender<Option<bool>>,
) {
    let NativeResume {
        harness,
        task_id,
        execution_ref,
        stdin,
        phase,
        events_path,
        task_dir,
        completion_policy,
        runner,
        lifecycle,
        activity_boundaries,
        machine,
        codec,
        replay,
        follow_offset,
    } = resume;
    let lines = follow::follow(events_path, follow_offset, phase.clone());
    let mut driver = Driver::new_recovered(
        harness,
        task_id,
        execution_ref,
        stdin,
        phase,
        lines,
        task_dir,
        completion_policy,
        runner,
        lifecycle,
        activity_boundaries,
        machine,
        codec,
        published,
    );
    for (span, events) in replay {
        driver.machine.observe(span);
        for event in events {
            let actions = driver.machine.native(event);
            driver.perform_replay(actions).await;
        }
    }
    let actions = driver.machine.resume_drain();
    driver.perform_replay(actions).await;
    driver.serve(&mut commands).await;
}

/// Replay the remaining native records of an execution whose shim/Harness is already gone,
/// checkpointing any newly observed lifecycle transition before the runtime converges Finish.
pub(crate) async fn replay_dead(
    machine: &mut Machine,
    replay: Vec<(Span, Vec<crate::harness::state::Native>)>,
    task_id: &TaskId,
    lifecycle: Option<&mpsc::UnboundedSender<RoundSignal>>,
    activity_boundaries: Option<&Arc<RoundBoundaryStore>>,
) {
    let mut pending_facts: Option<crate::harness::RoundFacts> = None;
    for (span, events) in replay {
        machine.observe(span);
        for event in events {
            let actions = machine.native(event);
            for action in actions {
                match action {
                    Action::RoundFacts { text, usage } => {
                        pending_facts = Some(crate::harness::RoundFacts { text, usage });
                    }
                    Action::Lifecycle { event, end_offset } => {
                        if let Some(boundaries) = activity_boundaries {
                            match &event {
                                LifecycleEvent::Begin { round_number, .. } => {
                                    boundaries.begin(task_id.clone(), *round_number, end_offset);
                                }
                                LifecycleEvent::Settle { round_number, .. } => {
                                    boundaries.settle(task_id, *round_number, end_offset);
                                }
                                _ => {}
                            }
                        }
                        let Some(lifecycle) = lifecycle else { continue };
                        let facts = if matches!(event, LifecycleEvent::Settle { .. }) {
                            pending_facts.take()
                        } else {
                            None
                        };
                        let (persisted, confirmed) = oneshot::channel();
                        let signal = RoundSignal {
                            event,
                            observed_at_ms: protocol::now_ms(),
                            end_offset,
                            facts,
                            persisted,
                        };
                        if lifecycle.send(signal).is_err() {
                            continue;
                        }
                        let _ = tokio::time::timeout(PERSIST_BOUND, confirmed).await;
                    }
                    _ => {}
                }
            }
        }
    }
}

impl Driver {
    /// The one driver for a resumed execution recovered from a surviving shim.
    #[allow(clippy::too_many_arguments)]
    fn new_recovered(
        _harness: Harness,
        task_id: TaskId,
        execution_ref: ExecutionRef,
        stdin: ControlInput,
        phase: watch::Receiver<ExecutionPhase>,
        lines: mpsc::Receiver<Record>,
        _task_dir: PathBuf,
        _completion_policy: CompletionPolicy,
        runner: ProcessRunner,
        lifecycle: Option<mpsc::UnboundedSender<RoundSignal>>,
        activity_boundaries: Option<Arc<RoundBoundaryStore>>,
        machine: Machine,
        codec: Codec,
        published: watch::Sender<Option<bool>>,
    ) -> Self {
        Self {
            published,
            task_id,
            execution_ref,
            codec,
            stdin: Some(stdin),
            lines,
            phase,
            runner,
            machine,
            replies: HashMap::new(),
            timers: Vec::new(),
            next_call: 0,
            terminating: false,
            blind: false,
            write_bound: RESPONSE_BOUND,
            lifecycle,
            activity_boundaries,
            persistence_lost: false,
            pending_facts: None,
        }
    }

    /// The one driver for `launch`, following `lines` from its socket list.
    fn new(
        launch: NativeLaunch,
        published: watch::Sender<Option<bool>>,
        lines: mpsc::Receiver<Record>,
    ) -> Self {
        Self {
            published,
            task_id: launch.task_id,
            execution_ref: launch.execution_ref,
            codec: (launch.harness.codec)(),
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
            lifecycle: launch.lifecycle,
            activity_boundaries: launch.activity_boundaries,
            persistence_lost: false,
            pending_facts: None,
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
        // ACP opens a Session before the startup prompt so later Round prompts reuse it.
        crate::harness::Handshake::Acp => open::acp(driver, task_dir, model).await?,
    }
    // Handing over the startup prompt is not execution evidence: only a native record opens
    // the first Round, so no `Starting` lifecycle signal is emitted for the launch itself.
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
                    // A short-lived process can write its final result and exit within
                    // one follower poll. Drain complete records, never infer settlement
                    // from EOF. A live descendant cannot hold this loop indefinitely.
                    self.published.send_replace(None);
                    let drain = async {
                        while let Some(record) = self.lines.recv().await {
                            self.on_record(&record).await;
                        }
                    };
                    let _ = tokio::time::timeout(PERSIST_BOUND, drain).await;
                    let actions = self.machine.exited();
                    self.perform(actions).await;
                    return;
                }
                record = self.lines.recv(), if !self.blind => match record {
                    Some(record) => self.on_record(&record).await,
                    None => self.on_follower_lost().await,
                },
                Some(message) = commands.recv() => {
                    if self.persistence_lost {
                        // The durable state is unknown: fail closed with no ACK. Dropping the
                        // sender makes the caller observe uncertainty, never acceptance.
                        drop(message);
                        continue;
                    }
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
    /// itself stays the ordinary bounded ProcessRunner cancel path, and no Round is settled
    /// here because termination is not yet proven.
    async fn on_follower_lost(&mut self) {
        tracing::warn!(task = %self.task_id, "native stdout is no longer followed; ending the execution");
        self.blind = true;
        let actions = self.machine.control_lost();
        self.perform(actions).await;
        self.terminate();
    }

    pub(super) async fn on_record(&mut self, record: &Record) {
        let Some(bytes) = record.bytes.as_ref() else {
            // An oversized frame is a real byte interval but no native evidence: it advances
            // the offset without opening or settling a Round.
            return;
        };
        self.machine.observe(Span {
            start: record.start,
            end: record.end,
        });
        let decoded = self.codec.decode(bytes);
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
        for (op, bytes) in decoded.followups {
            let written = if self.write(&bytes).await {
                Written::Ok
            } else {
                Written::Failed
            };
            let actions = self.machine.written(op, written);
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

    /// Perform one replayed transition: old native writes are never repeated, while a
    /// settlement observed during the disconnected window is checkpointed and any resulting
    /// ordinary close action is honored.
    async fn perform_replay(&mut self, actions: Vec<Action>) {
        let mut queue: VecDeque<Action> = actions.into();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Native { .. } => {}
                Action::CloseStdin => {
                    if let Some(input) = self.stdin.take() {
                        input.close().await;
                    }
                }
                Action::Terminate => self.terminate(),
                Action::Reply { .. } => {}
                Action::Arm { timer, after } => {
                    self.timers.push((Instant::now() + after, timer));
                }
                Action::RoundFacts { text, usage } => {
                    self.pending_facts = Some(crate::harness::RoundFacts { text, usage });
                }
                Action::Lifecycle { event, end_offset } => {
                    if let Some(boundaries) = &self.activity_boundaries {
                        match &event {
                            LifecycleEvent::Begin { round_number, .. } => {
                                boundaries.begin(self.task_id.clone(), *round_number, end_offset);
                            }
                            LifecycleEvent::Settle { round_number, .. } => {
                                boundaries.settle(&self.task_id, *round_number, end_offset);
                            }
                            _ => {}
                        }
                    }
                    self.emit_lifecycle(event, end_offset).await;
                    if self.persistence_lost {
                        self.published.send_replace(None);
                        return;
                    }
                }
            }
        }
        publish(&self.machine, &self.published);
    }

    /// Perform actions in order, feeding write results back into the machine.
    async fn perform(&mut self, actions: Vec<Action>) {
        let mut queue: VecDeque<Action> = actions.into();
        while let Some(action) = queue.pop_front() {
            match action {
                Action::Native { op, command } => {
                    if self.persistence_lost {
                        // Never start native work whose lifecycle boundary could not be made
                        // durable: fail closed instead.
                        continue;
                    }
                    let result = match self.codec.encode(op, &command) {
                        None => Written::NoActiveTurn,
                        Some(encoded) if self.write(&encoded.bytes).await => {
                            if encoded.staged {
                                Written::Staged
                            } else {
                                Written::Ok
                            }
                        }
                        Some(_) => Written::Failed,
                    };
                    queue.extend(self.machine.written(op, result));
                }
                Action::CloseStdin => {
                    // Closing stdin is EOF: the Harness's orderly shutdown request.
                    if let Some(input) = self.stdin.take() {
                        input.close().await;
                    }
                }
                Action::Terminate => self.terminate(),
                Action::Reply { call, answer } => {
                    // After a lost persistence confirmation the durable state is unknown, so
                    // no caller is acknowledged: dropping the sender resolves the wait as
                    // uncertain instead of falsely reporting an accepted transition.
                    if self.persistence_lost {
                        continue;
                    }
                    if let Some(reply) = self.replies.remove(&call) {
                        publish(&self.machine, &self.published);
                        let _ = reply.send(answer);
                    }
                }
                Action::Arm { timer, after } => self.timers.push((Instant::now() + after, timer)),
                Action::RoundFacts { text, usage } => {
                    self.pending_facts = Some(crate::harness::RoundFacts { text, usage });
                }
                Action::Lifecycle { event, end_offset } => {
                    if let Some(boundaries) = &self.activity_boundaries {
                        match &event {
                            LifecycleEvent::Begin { round_number, .. } => {
                                boundaries.begin(self.task_id.clone(), *round_number, end_offset);
                            }
                            LifecycleEvent::Settle { round_number, .. } => {
                                boundaries.settle(&self.task_id, *round_number, end_offset);
                            }
                            _ => {}
                        }
                    }
                    self.emit_lifecycle(event, end_offset).await;
                    if self.persistence_lost {
                        self.replies.clear();
                        self.published.send_replace(None);
                        self.stdin = None;
                        self.terminate();
                        return;
                    }
                }
            }
        }
        publish(&self.machine, &self.published);
    }

    /// Hand one lifecycle event to the runtime and await its durable confirmation boundedly
    /// before any later action (and therefore any reply) is performed.
    ///
    /// A lost confirmation is unsafe: the durable state is unknown, so the driver stops
    /// accepting native work and converges through the ordinary close path.
    async fn emit_lifecycle(&mut self, event: LifecycleEvent, end_offset: u64) {
        let Some(lifecycle) = self.lifecycle.as_ref() else {
            return;
        };
        let facts = if matches!(event, LifecycleEvent::Settle { .. }) {
            self.pending_facts.take()
        } else {
            None
        };
        let (persisted, confirmed) = oneshot::channel();
        let signal = RoundSignal {
            event,
            observed_at_ms: protocol::now_ms(),
            end_offset,
            facts,
            persisted,
        };
        if lifecycle.send(signal).is_err() {
            tracing::warn!(task = %self.task_id, "lifecycle runtime is gone; state is unknown");
            self.persistence_lost = true;
            return;
        }
        match tokio::time::timeout(PERSIST_BOUND, confirmed).await {
            Ok(Ok(())) => {}
            Ok(Err(_)) | Err(_) => {
                tracing::warn!(
                    task = %self.task_id,
                    "lifecycle persistence was not confirmed; no further native work is accepted"
                );
                self.persistence_lost = true;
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
        let written = tokio::time::timeout(self.write_bound, stdin.write(bytes)).await;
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
}
