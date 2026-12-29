//! The per-execution driver task: the single serialized loop over native records, control
//! requests, timers and the execution's exit.
//!
//! Native bytes are the only source of truth for Round boundaries: each decoded record is
//! applied with its exact `events.jsonl` interval, so a Round begins before the record that
//! proves work and settles after the record that drains it. Every emitted lifecycle signal is
//! handed to the runtime and awaited boundedly before the caller's answer is released.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use protocol::{ControlAnswer, ExecutionRef, TaskId};
use tokio::sync::{mpsc, oneshot, watch};
use tokio::time::Instant;

use super::codec::{Codec, RecoveryCheckpoint};
use super::follow::Record;
use super::state::{Action, Call, Machine, Span, Timer, Written, RESPONSE_BOUND};
use super::{follow, open, RoundSignal};
use crate::activity::tail::RoundBoundaryStore;
use crate::adapter::runner::{sleep_until, ExecutionPhase, ProcessRunner};
use crate::harness::control::{ControlMsg, NativeLaunch, Opened};
use crate::harness::Harness;
use crate::shim::ControlInput;

mod actions;
mod replay;

pub(crate) use replay::{replay_dead, run_recovered};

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
    /// Pre-decode codec state for a Begin emitted while processing the current record.
    pub(super) opening_checkpoint: Option<RecoveryCheckpoint>,
}

pub(crate) async fn run(
    mut launch: NativeLaunch,
    mut commands: mpsc::Receiver<ControlMsg>,
    opened: oneshot::Sender<Opened>,
    published: watch::Sender<Option<bool>>,
) {
    let harness = launch.harness;
    let task_dir = std::mem::take(&mut launch.task_dir);
    let model = launch.model.take();
    let startup_prompt = std::mem::take(&mut launch.startup_prompt);
    let lines = follow::follow(
        std::mem::take(&mut launch.events_path),
        launch.start_offset,
        launch.phase.clone(),
    );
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

impl Driver {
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
            opening_checkpoint: None,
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
                _ = stopped(&mut self.phase) => return self.on_stopped().await,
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
                    self.on_control(message).await;
                }
                () = sleep_until(next_timer), if next_timer.is_some() => {}
            }
            // Preserve the ready record's priority over a simultaneous timeout, but
            // don't let a continuously nonempty stream starve the deadline forever.
            if next_timer.is_some_and(|at| at <= Instant::now()) {
                self.fire_timers().await;
            }
        }
    }

    async fn on_control(&mut self, message: ControlMsg) {
        self.next_call += 1;
        let call = self.next_call;
        self.replies.insert(call, message.reply);
        let actions = self.machine.control(call, &message.request);
        self.perform(actions).await;
    }

    async fn on_stopped(&mut self) {
        self.published.send_replace(None);
        // A short-lived process can write its final result and exit within one follower
        // poll. Bound the drain in case a descendant keeps the stream open.
        let drain = async {
            while let Some(record) = self.lines.recv().await {
                self.on_record(&record).await;
            }
        };
        let _ = tokio::time::timeout(PERSIST_BOUND, drain).await;
        let actions = self.machine.exited();
        self.perform(actions).await;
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
        self.on_control_lost().await;
        self.terminate();
    }

    async fn on_control_lost(&mut self) {
        let actions = self.machine.control_lost();
        self.perform(actions).await;
    }

    pub(super) async fn on_record(&mut self, record: &Record) {
        let Some(bytes) = record.bytes.as_ref() else {
            // An oversized frame is a real byte interval but no native evidence: it advances
            // the offset without opening or settling a Round.
            return;
        };
        // A Round begins before the native record that proves work. Capture the codec state
        // at that exact boundary before decoding the record; it is retained only if a Begin
        // action is actually emitted.
        self.opening_checkpoint = self.machine.expects_round_evidence().then(|| {
            RecoveryCheckpoint::capture(
                record.start,
                self.machine.recovery_capabilities(),
                &self.codec,
            )
        });
        self.machine.observe(Span {
            start: record.start,
            end: record.end,
        });
        let decoded = self.codec.decode(bytes);
        for reply in decoded.replies {
            // A failed write closes stdin, so no later reply can be delivered.
            if !self.write(&reply).await {
                self.on_control_lost().await;
                break;
            }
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
        self.opening_checkpoint = None;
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

#[cfg(test)]
mod tests;
