//! A fake interactive Harness adapter: real process-group submit and cancel (through the
//! plain process adapter running `sleep`), with scripted native `control` answers.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use myrlet_protocol::{
    CancelState, ControlAnswer, ControlCapabilities, ControlOutcome, ExecutionCondition,
    ExecutionControlState, ExecutionRef, TaskControlPayload,
};
use myrlet_worker::{AdapterError, ExecutorAdapter, HandlingEnded, ProcessAdapter, SubmitRequest};
use tokio::sync::mpsc::Sender;

/// How the fake answers one control request: after a delay, with an answer.
pub type Responder = Box<dyn Fn(&TaskControlPayload) -> (Duration, ControlAnswer) + Send + Sync>;

pub struct FakeInteractive {
    inner: ProcessAdapter,
    responder: Responder,
    controls: Mutex<Vec<TaskControlPayload>>,
    cancels: AtomicUsize,
    submit_delay: Duration,
}

impl FakeInteractive {
    /// A fake whose execution is `sleep <seconds>`.
    pub fn new(seconds: u32, responder: Responder) -> Arc<Self> {
        Self::slow(seconds, Duration::ZERO, responder)
    }

    /// A fake whose `submit` takes `submit_delay` before spawning (a slow native open).
    pub fn slow(seconds: u32, submit_delay: Duration, responder: Responder) -> Arc<Self> {
        Arc::new(Self {
            submit_delay,
            inner: ProcessAdapter::new(
                Some("/bin/sh".into()),
                vec!["-c".to_owned(), format!("exec sleep {seconds}")],
            ),
            responder,
            controls: Mutex::new(Vec::new()),
            cancels: AtomicUsize::new(0),
        })
    }

    /// Every control request the runtime forwarded, in order.
    pub fn controls(&self) -> Vec<TaskControlPayload> {
        self.controls.lock().unwrap().clone()
    }

    /// How many times `cancel` ran.
    pub fn cancels(&self) -> usize {
        self.cancels.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl ExecutorAdapter for FakeInteractive {
    async fn submit(
        &self,
        req: SubmitRequest,
        on_exit: Sender<HandlingEnded>,
    ) -> Result<ExecutionRef, AdapterError> {
        tokio::time::sleep(self.submit_delay).await;
        self.inner.submit(req, on_exit).await
    }

    async fn cancel(&self, execution_ref: &ExecutionRef) -> CancelState {
        self.cancels.fetch_add(1, Ordering::SeqCst);
        self.inner.cancel(execution_ref).await
    }

    async fn control(
        &self,
        _execution_ref: &ExecutionRef,
        request: &TaskControlPayload,
    ) -> ControlAnswer {
        self.controls.lock().unwrap().push(request.clone());
        let (delay, answer) = (self.responder)(request);
        tokio::time::sleep(delay).await;
        answer
    }
}

/// A live state in `condition` with an optional wait deadline.
pub fn state(
    condition: ExecutionCondition,
    wait_deadline_ms: Option<i64>,
) -> ExecutionControlState {
    ExecutionControlState {
        capabilities: ControlCapabilities {
            pause: true,
            resume: true,
            steer: false,
            follow_up: true,
            pause_stops_tools: true,
        },
        condition,
        turn_active: condition == ExecutionCondition::Running,
        wait_deadline_ms,
        wait_remaining_ms: wait_deadline_ms.map(|at| (at - myrlet_protocol::now_ms()).max(0)),
        queued_messages: 0,
        held_messages: 0,
    }
}

/// An `accepted` answer carrying `state`.
pub fn accepted(state: ExecutionControlState) -> ControlAnswer {
    ControlAnswer {
        outcome: ControlOutcome::Accepted,
        delivery: None,
        reason: None,
        state: Some(state),
    }
}
