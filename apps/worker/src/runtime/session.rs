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

use protocol::HubHeartbeatAckPayload;
use protocol::HubWakeupPayload;
use protocol::SlotId;
use protocol::TaskCancelPayload;
use protocol::TaskCancelledAckPayload;
use protocol::TaskControlPayload;
use protocol::WorkerByePayload;
use protocol::WorkerHeartbeatPayload;
use protocol::WorkerHelloPayload;
use protocol::WorkerWireEnvelope;
use protocol::WorkerWireKind;
use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;

use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, Interval, MissedTickBehavior};
use worker_sdk::session::{self, HandshakeError};
use worker_sdk::wss::{self, HubSink, WssError};

use super::control::{ControlReplies, ControlReplyOut, CONTROL_REPLY_QUEUE};
use super::{RuntimeCore, RuntimeError};
use crate::boundary::{self, Boundary};

/// How one WSS session ended.
pub(super) enum Outcome {
    /// Shutdown was requested and `worker.bye` was attempted if connected.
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
    RetryCancel,
    Reconnect,
    InventorySync,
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
        let hello = WorkerHelloPayload {
            inventory: self.inventory(),
            retained_task_ids: self.store.retained_task_ids(),
        };
        let registered = session::connect_and_register(&hub_url, &self.creds, &self.tls, hello);
        let registered = tokio::select! {
            _ = shutdown.wait_for(|requested| *requested) => {
                self.shutting_down.store(true, std::sync::atomic::Ordering::SeqCst);
                return Ok(Outcome::Shutdown);
            }
            result = registered => match result {
                Ok(registered) => registered,
                Err(HandshakeError::TimedOut) => {
                    tracing::warn!("worker handshake timed out before hub.welcome");
                    return Ok(Outcome::Lost);
                }
                // A transport or framing failure is retryable, but it stays an `Err` so the
                // connect loop keeps its escalating backoff instead of resetting it.
                Err(error) => return Err(RuntimeError::Handshake(error)),
            }
        };
        let welcome = registered.welcome;
        let (mut sink, mut source) = (registered.sink, registered.source);
        // The Worker may have started before its local Hub created `MYRLET_HOME/hub/*`. The
        // first check runs before the Worker touches any Hub, so a footprint that appeared
        // since then is only visible here; re-apply the rule before this session is used, so
        // no connection token is published for an unacknowledged shared data root.
        self.recheck_boundary()?;
        self.session.set_connection(welcome.connection_id.clone());
        self.clear_slot_avoidance();
        tracing::info!("worker session established");
        let lease_ttl = Duration::from_millis(welcome.lease_ttl_ms.max(1));
        let heartbeat = Duration::from_millis(welcome.heartbeat_interval_ms.max(100));
        let mut ticker = tokio::time::interval(heartbeat);
        ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // Resolve the single ambiguous admission before admitting new work. The
        // independent report loop handles all prior HTTP writes.
        self.heartbeat_while(&mut ticker, &mut sink, self.retry_pending_claim())
            .await??;
        let mut retries = tokio::time::interval(Duration::from_secs(2));
        retries.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut after = None;

        let mut deadline = Instant::now() + lease_ttl;
        let (control_tx, mut control_rx) = mpsc::channel(CONTROL_REPLY_QUEUE);

        loop {
            let step = tokio::select! {
                changed = shutdown.changed() => Step::Signal(changed.is_err()),
                () = self.reconnect.notified() => Step::Reconnect,
                () = self.inventory_sync.notified() => Step::InventorySync,
                _ = ticker.tick() => {
                    if Instant::now() >= deadline {
                        Step::LeaseExpired
                    } else {
                        Step::Heartbeat
                    }
                }
                _ = retries.tick() => Step::RetryCancel,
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
                    self.send_bye(sink).await;
                    return Ok(Outcome::Shutdown);
                }
                Step::RetryCancel => {
                    // Pending until any Hub ACK: an ACK with `recorded: false` is an
                    // authoritative refusal (e.g. an already terminal Task), not a retry hint.
                    if let Some((id, cancel)) = self.store.pending_cancel(after.as_ref()) {
                        self.send_cancelled(&mut sink, &id, cancel.state, cancel.reason)
                            .await?;
                        after = Some(id);
                    }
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
                Step::InventorySync => {
                    if self.pending_inventory.is_pending() {
                        if let Err(error) = self.send_heartbeat(&mut sink).await {
                            tracing::warn!(%error, "inventory heartbeat could not be sent");
                            return Ok(self.lost());
                        }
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
                            .handle_frame(&mut sink, envelope, &mut ticker, &control_tx)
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
    /// The session keeps sending heartbeats while it drives a claim or saves a cancel ACK.
    async fn handle_frame(
        self: &Arc<Self>,
        sink: &mut HubSink,
        envelope: WorkerWireEnvelope<Value>,
        ticker: &mut Interval,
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
                if !ack.recorded {
                    tracing::debug!(
                        task = %ack.task_id,
                        "hub authoritatively declined the cancellation answer; retiring it"
                    );
                }
                // The per-Task reconcile lock may be held by an in-flight HTTP reconcile.
                self.heartbeat_while(ticker, sink, self.mark_cancel_acked(&ack.task_id))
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
                self.handle_cancel(sink, cancel, ticker).await?;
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
    /// the session loop: claim replay and adapter cancellation.
    /// The future is pinned and polled repeatedly, so cancelling a heartbeat tick never drops
    /// the work in progress.
    pub(super) async fn heartbeat_while<T>(
        &self,
        ticker: &mut Interval,
        sink: &mut HubSink,
        future: impl Future<Output = T>,
    ) -> Result<T, RuntimeError> {
        session::heartbeat_while(
            ticker,
            sink,
            &self.creds.worker_id,
            || self.heartbeat_payload(),
            future,
        )
        .await
        .map_err(RuntimeError::Wss)
    }

    /// The heartbeat body: connection liveness plus the current freshness of the Worker's live
    /// interactive executions. It carries no business state; the Hub derives actionable idle
    /// from the last committed lifecycle plus this freshness, never from a heartbeat.
    fn heartbeat_payload(&self) -> WorkerHeartbeatPayload {
        WorkerHeartbeatPayload {
            live_task_ids: super::control::live_control_task_ids(self),
            metrics: self.latest_metrics.take_valid(),
            inventory: self.pending_inventory.take(),
        }
    }

    pub(super) async fn send_heartbeat(&self, sink: &mut HubSink) -> Result<(), RuntimeError> {
        self.send_frame(
            sink,
            WorkerWireKind::WorkerHeartbeat,
            None,
            self.heartbeat_payload(),
        )
        .await
    }

    /// Write one control answer on the session its request arrived on.
    async fn send_control_reply(
        &self,
        sink: &mut HubSink,
        out: ControlReplyOut,
    ) -> Result<(), RuntimeError> {
        let mut envelope = session::envelope(
            &self.creds.worker_id,
            WorkerWireKind::TaskControlResult,
            None,
            out.reply,
        );
        envelope.reply_to = Some(out.reply_to);
        wss::send(sink, &envelope).await?;
        Ok(())
    }

    async fn send_bye(&self, sink: HubSink) {
        let payload = WorkerByePayload {
            reason: Some("worker shutting down".to_owned()),
        };
        let bye = session::envelope(
            &self.creds.worker_id,
            WorkerWireKind::WorkerBye,
            None,
            payload,
        );
        // Leave room inside the process guard for local drain even if the peer stopped reading.
        let budget = Duration::from_millis(self.shutdown_timeout_ms().min(1_000));
        if let Err(error) = wss::send_and_close(sink, &bye, budget).await {
            tracing::warn!(%error, "worker session could not close gracefully");
        }
    }

    pub(super) async fn send_frame<T: Serialize>(
        &self,
        sink: &mut HubSink,
        kind: WorkerWireKind,
        slot_id: Option<SlotId>,
        payload: T,
    ) -> Result<(), RuntimeError> {
        session::send_frame(sink, &self.creds.worker_id, kind, slot_id, payload)
            .await
            .map_err(RuntimeError::Wss)
    }
}
