//! One authenticated Hub WSS session: hello/welcome handshake, lease-bounded heartbeats,
//! and inbound control-frame dispatch. A lost session never proves that local execution
//! stopped. There is no epoch and no resync: `hub.welcome` carries the in-memory
//! `connectionId` every HTTP write must present.
//!
//! `task.control` is answered off this loop (`control.rs`); its replies come back through a
//! channel owned by this one session and are written here with `replyTo` set to the request
//! frame's `messageId`. The channel dies with the session, so a late answer is never sent on
//! a newer connection.

use std::future::Future;
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use myrlet_protocol::HubHeartbeatAckPayload;
use myrlet_protocol::HubWakeupPayload;
use myrlet_protocol::HubWelcomePayload;
use myrlet_protocol::SlotId;
use myrlet_protocol::TaskCancelPayload;
use myrlet_protocol::TaskCancelledAckPayload;
use myrlet_protocol::TaskControlPayload;
use myrlet_protocol::WorkerByePayload;
use myrlet_protocol::WorkerHeartbeatPayload;
use myrlet_protocol::WorkerHelloPayload;
use myrlet_protocol::WorkerInventory;
use myrlet_protocol::WorkerWireEnvelope;
use myrlet_protocol::WorkerWireKind;
use myrlet_protocol::WORKER_PROTOCOL_VERSION;
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, Interval, MissedTickBehavior};

use super::control::{ControlReplies, ControlReplyOut, CONTROL_REPLY_QUEUE};
use super::{RuntimeCore, RuntimeError};
use crate::boundary::{self, Boundary};
use crate::wss::{self, HubSink, HubSource, WssError};

/// How one WSS session ended.
pub(super) enum Outcome {
    /// Shutdown was requested and `worker.bye` was sent.
    Shutdown,
    /// The connection or lease was lost; reconnect with backoff.
    Lost,
}

/// One event selected from the live session.
enum Step {
    /// The shutdown channel changed; `true` means its sender was dropped.
    Signal(bool),
    Heartbeat,
    LeaseExpired,
    Reconnect,
    Frame(Box<Result<Option<WorkerWireEnvelope<Value>>, WssError>>),
    ControlReply(Box<ControlReplyOut>),
}

impl RuntimeCore {
    /// Re-apply the execution-boundary rule before a new session is used.
    ///
    /// Runs on every connection, including a reconnect, so a footprint created after startup
    /// is caught before any connection token is published. The warning prints once per process
    /// (`boundary::warn_shared`), so reconnects are silent.
    fn recheck_boundary(&self) -> Result<(), RuntimeError> {
        let boundary = boundary::resolve(&self.home).map_err(RuntimeError::Boundary)?;
        if boundary == Boundary::Shared {
            // `warn_shared` prints at most once per process, so a reconnect is silent.
            boundary::warn_shared();
        }
        Ok(())
    }

    /// Serve one connection until shutdown or loss.
    pub(super) async fn session(
        self: &Arc<Self>,
        shutdown: &mut watch::Receiver<bool>,
    ) -> Result<Outcome, RuntimeError> {
        let hub_url = self.hub_url();
        // A pending connect, hello, or welcome has no frame to observe shutdown, so select on
        // the shutdown channel itself. Without this a `SIGTERM` during the handshake leaves the
        // session future pending until an external bound fires, and `drain` never runs.
        let handshake = async {
            let socket = wss::connect(&hub_url, &self.creds.credential, &self.tls).await?;
            let (mut sink, mut source) = socket.split();
            // Record the inventory this `worker.hello` reports, so a scheduling change that
            // lands before `hub.welcome` is not mistaken for an already-current session.
            let sent_inventory = self.send_hello(&mut sink).await?;
            let welcome = await_welcome(&mut source).await?;
            Ok::<_, RuntimeError>((sink, source, welcome, sent_inventory))
        };
        let (mut sink, mut source, welcome, sent_inventory) = tokio::select! {
            _ = shutdown.wait_for(|requested| *requested) => {
                self.shutting_down.store(true, std::sync::atomic::Ordering::SeqCst);
                return Ok(Outcome::Shutdown);
            }
            result = tokio::time::timeout(Duration::from_millis(myrlet_protocol::LEASE_TTL_MS), handshake) => {
                match result {
                    Ok(result) => result?,
                    Err(_) => {
                        tracing::warn!("worker handshake timed out before hub.welcome");
                        return Ok(Outcome::Lost);
                    }
                }
            }
        };
        if welcome.worker_id != self.creds.worker_id {
            return Err(RuntimeError::WorkerMismatch {
                reported: welcome.worker_id,
                expected: self.creds.worker_id.clone(),
            });
        }
        // A Worker must disconnect when the Hub is not the one its credential is bound to.
        if welcome.hub_id != self.creds.hub_id {
            return Err(RuntimeError::HubMismatch {
                reported: welcome.hub_id,
                expected: self.creds.hub_id.clone(),
            });
        }
        if welcome.connection_id.is_empty() {
            return Err(RuntimeError::NoConnectionId);
        }
        // The Worker may have started before its local Hub created `MYRLET_HOME/hub/*`. The
        // first check runs before the Worker touches any Hub, so a footprint that appeared
        // since then is only visible here; re-apply the rule before this session is used, so
        // no connection token is published for an unacknowledged shared data root.
        self.recheck_boundary()?;
        {
            // The config writer invalidates the token under this same inventory lock.
            let state = self.state();
            if state.inventory != sent_inventory {
                return Ok(self.lost());
            }
            self.session.set_connection(welcome.connection_id.clone());
        }
        tracing::info!("worker session established");
        // The lease starts before the replay prelude. The ticker and the heartbeat helper are
        // created first, so a large claim replay or report backlog still sends heartbeats and
        // cannot let the Hub lease expire while the prelude runs serially.
        let lease_ttl = Duration::from_millis(welcome.lease_ttl_ms.max(1));
        let heartbeat = Duration::from_millis(welcome.heartbeat_interval_ms.max(100));
        let mut ticker = tokio::time::interval(heartbeat);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Replay the outstanding claim and flush any unacknowledged reports under the new
        // token before admitting anything else.
        self.heartbeat_while(&mut ticker, &mut sink, self.retry_pending_claim())
            .await??;
        self.flush_pending(&mut sink, &mut ticker).await?;

        let mut deadline = Instant::now() + lease_ttl;
        let (control_tx, mut control_rx) = mpsc::channel(CONTROL_REPLY_QUEUE);

        loop {
            let step = tokio::select! {
                changed = shutdown.changed() => Step::Signal(changed.is_err()),
                () = self.reconnect.notified() => Step::Reconnect,
                _ = ticker.tick() => {
                    if Instant::now() >= deadline {
                        Step::LeaseExpired
                    } else {
                        Step::Heartbeat
                    }
                }
                frame = wss::next(&mut source) => Step::Frame(Box::new(frame)),
                Some(reply) = control_rx.recv() => Step::ControlReply(Box::new(reply)),
            };
            match step {
                Step::Signal(closed) => {
                    if !closed && !*shutdown.borrow() {
                        continue;
                    }
                    self.shutting_down
                        .store(true, std::sync::atomic::Ordering::SeqCst);
                    // The session is over, so no HTTP write can be authenticated with this
                    // connection token. Dropping it first makes "shutdown never fabricates a
                    // Finish" hold even for an in-flight reconciliation that already passed
                    // the shutdown check before the socket closed.
                    self.session.clear_connection();
                    self.send_bye(&mut sink).await;
                    let _ = sink.close().await;
                    return Ok(Outcome::Shutdown);
                }
                Step::Reconnect => {
                    // A queued notification may belong to the previous session.
                    if self.session.connection_id().is_none() {
                        return Ok(self.lost());
                    }
                }
                Step::LeaseExpired => {
                    tracing::warn!("hub lease expired without a frame; reconnecting");
                    return Ok(self.lost());
                }
                Step::Heartbeat => {
                    if let Err(error) = self.send_heartbeat(&mut sink).await {
                        tracing::warn!(%error, "worker.heartbeat could not be sent");
                        return Ok(self.lost());
                    }
                }
                Step::ControlReply(reply) => {
                    if let Err(error) = self.send_control_reply(&mut sink, *reply).await {
                        tracing::warn!(%error, "task.control_result could not be sent");
                        return Ok(self.lost());
                    }
                }
                Step::Frame(boxed) => match *boxed {
                    Ok(Some(envelope)) => {
                        match self
                            .handle_frame(&mut sink, envelope, &mut ticker, heartbeat, &control_tx)
                            .await
                        {
                            Ok(true) => deadline = Instant::now() + lease_ttl,
                            Ok(false) => {}
                            Err(error) => {
                                tracing::warn!(%error, "inbound frame could not be handled");
                                return Ok(self.lost());
                            }
                        }
                    }
                    Ok(None) => {
                        tracing::info!("hub closed the worker session");
                        return Ok(self.lost());
                    }
                    Err(error) => {
                        tracing::warn!(%error, "worker session read failed");
                        return Ok(self.lost());
                    }
                },
            }
        }
    }

    /// Drop the live session token; pending HTTP reports then wait for the next welcome.
    fn lost(&self) -> Outcome {
        self.session.clear_connection();
        Outcome::Lost
    }

    /// Dispatch one inbound frame on the session loop.
    ///
    /// `hub.wakeup` can perform an HTTP claim round-trip that outlives the lease, and a
    /// `task.cancelled` ack can wait on a per-Task reconcile lock held by an HTTP reconcile,
    /// so both are driven with [`heartbeat_while`](Self::heartbeat_while) on the session's
    /// own ticker, exactly like the reconnect replay. No other serial work here adds a task.
    async fn handle_frame(
        self: &Arc<Self>,
        sink: &mut HubSink,
        envelope: WorkerWireEnvelope<Value>,
        ticker: &mut Interval,
        heartbeat: Duration,
        control: &ControlReplies,
    ) -> Result<bool, RuntimeError> {
        if envelope.worker_id != self.creds.worker_id {
            return Ok(false);
        }
        let WorkerWireEnvelope {
            kind,
            payload,
            message_id,
            ..
        } = envelope;
        match kind {
            WorkerWireKind::HubHeartbeatAck => {
                let _: HubHeartbeatAckPayload = serde_json::from_value(payload)?;
            }
            WorkerWireKind::TaskCancelledAck => {
                let ack: TaskCancelledAckPayload = serde_json::from_value(payload)?;
                // The per-Task reconcile lock may be held by an in-flight HTTP reconcile.
                self.heartbeat_while(
                    ticker,
                    sink,
                    self.mark_cancel_acked(&ack.task_id, ack.recorded),
                )
                .await?;
            }
            WorkerWireKind::HubWakeup => {
                let wakeup: HubWakeupPayload = serde_json::from_value(payload)?;
                // The claim is an HTTP round-trip on this loop; a slow reply must not let
                // the Hub lease expire before the claim is admitted or the session drops.
                self.heartbeat_while(ticker, sink, self.handle_wakeup(wakeup))
                    .await??;
            }
            WorkerWireKind::TaskCancel => {
                let cancel: TaskCancelPayload = serde_json::from_value(payload)?;
                self.handle_cancel(sink, cancel, heartbeat).await?;
            }
            // The closed matrix has exactly five remaining kinds. Four are Worker-direction
            // frames that a Hub must never send, and `hub.welcome` after the handshake is a
            // duplicate. None may be accepted silently.
            WorkerWireKind::WorkerHello
            | WorkerWireKind::WorkerHeartbeat
            | WorkerWireKind::WorkerBye
            | WorkerWireKind::TaskCancelled => {
                tracing::debug!(
                    kind = ?kind,
                    "ignoring a Worker-direction frame received from the Hub"
                );
            }
            WorkerWireKind::HubWelcome => {
                tracing::debug!("ignoring a duplicate hub.welcome within a live session");
            }
            WorkerWireKind::TaskControl => {
                let request: TaskControlPayload = serde_json::from_value(payload)?;
                self.spawn_control(message_id, request, control.clone());
            }
            WorkerWireKind::TaskControlResult => {
                tracing::debug!("ignoring a Worker-direction task.control_result from the Hub");
            }
        }
        Ok(true)
    }

    /// Drive one future to completion while keeping the Hub lease alive.
    ///
    /// This is the shared heartbeat policy for serial work that would otherwise run without
    /// the session loop: claim replay, reconnect report flushes, and adapter cancellation.
    /// The future is pinned and polled repeatedly, so cancelling a heartbeat tick never drops
    /// the work in progress.
    pub(super) async fn heartbeat_while<T>(
        &self,
        ticker: &mut Interval,
        sink: &mut HubSink,
        future: impl Future<Output = T>,
    ) -> Result<T, RuntimeError> {
        let mut future = std::pin::pin!(future);
        loop {
            tokio::select! {
                value = future.as_mut() => return Ok(value),
                _ = ticker.tick() => self.send_heartbeat(sink).await?,
            }
        }
    }

    /// Send `worker.hello` and return the inventory it reported.
    async fn send_hello(&self, sink: &mut HubSink) -> Result<WorkerInventory, RuntimeError> {
        let payload = WorkerHelloPayload {
            inventory: self.inventory(),
            retained_task_ids: self.store.retained_task_ids(),
        };
        let envelope = self.envelope(WorkerWireKind::WorkerHello, None, payload);
        wss::send(sink, &envelope).await?;
        Ok(envelope.payload.inventory)
    }

    pub(super) async fn send_heartbeat(&self, sink: &mut HubSink) -> Result<(), RuntimeError> {
        self.send_frame(
            sink,
            WorkerWireKind::WorkerHeartbeat,
            None,
            WorkerHeartbeatPayload {},
        )
        .await
    }

    /// Write one control answer on the session its request arrived on.
    async fn send_control_reply(
        &self,
        sink: &mut HubSink,
        out: ControlReplyOut,
    ) -> Result<(), RuntimeError> {
        let mut envelope = self.envelope(WorkerWireKind::TaskControlResult, None, out.reply);
        envelope.reply_to = Some(out.reply_to);
        wss::send(sink, &envelope).await?;
        Ok(())
    }

    async fn send_bye(&self, sink: &mut HubSink) {
        let payload = WorkerByePayload {
            reason: Some("worker shutting down".to_owned()),
        };
        if let Err(error) = self
            .send_frame(sink, WorkerWireKind::WorkerBye, None, payload)
            .await
        {
            tracing::warn!(%error, "worker.bye could not be sent");
        }
    }

    pub(super) async fn send_frame<T: Serialize>(
        &self,
        sink: &mut HubSink,
        kind: WorkerWireKind,
        slot_id: Option<SlotId>,
        payload: T,
    ) -> Result<(), RuntimeError> {
        let envelope = self.envelope(kind, slot_id, payload);
        wss::send(sink, &envelope).await?;
        Ok(())
    }

    fn envelope<T>(
        &self,
        kind: WorkerWireKind,
        slot_id: Option<SlotId>,
        payload: T,
    ) -> WorkerWireEnvelope<T> {
        WorkerWireEnvelope {
            v: WORKER_PROTOCOL_VERSION.to_owned(),
            kind,
            message_id: format!("msg_{}", uuid::Uuid::new_v4().simple()),
            worker_id: self.creds.worker_id.clone(),
            slot_id,
            sent_at_ms: crate::now_ms(),
            reply_to: None,
            payload,
        }
    }
}

async fn await_welcome(source: &mut HubSource) -> Result<HubWelcomePayload, RuntimeError> {
    loop {
        let Some(envelope) = wss::next(source).await? else {
            return Err(RuntimeError::NoWelcome);
        };
        if envelope.kind == WorkerWireKind::HubWelcome {
            return Ok(serde_json::from_value(envelope.payload)?);
        }
    }
}
