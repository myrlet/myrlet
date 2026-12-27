//! One authenticated Hub WSS session: the registration hello/welcome handshake with its
//! bounded timeout, welcome validation, envelope construction, frame send helpers, and the
//! keep-the-lease-alive heartbeat driver shared by serial Worker work.
//!
//! This module owns transport and framing only. What a heartbeat reports, which claim is
//! pending, and what inbound frames do remain the official Worker's runtime decisions.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;

use futures::StreamExt;
use protocol::HubWelcomePayload;
use protocol::SlotId;
use protocol::WorkerHeartbeatPayload;
use protocol::WorkerHelloPayload;
use protocol::WorkerId;
use protocol::WorkerWireEnvelope;
use protocol::WorkerWireKind;
use protocol::LEASE_TTL_MS;
use serde::Serialize;
use tokio::time::Interval;

use crate::wss::{self, HubSink, HubSource, WssError};

/// A socket that finished the registration handshake and passed welcome validation.
pub struct Registered {
    pub sink: HubSink,
    pub source: HubSource,
    pub welcome: HubWelcomePayload,
}

/// How the registration handshake failed. None of these is a Task outcome.
#[derive(Debug, thiserror::Error)]
pub enum HandshakeError {
    #[error(transparent)]
    Transport(#[from] WssError),
    /// No `hub.welcome` arrived within the lease bound.
    #[error("worker handshake timed out before hub.welcome")]
    TimedOut,
    /// The socket closed before `hub.welcome`.
    #[error("the Hub closed the connection before hub.welcome")]
    Closed,
    #[error("hub.welcome is not a valid payload")]
    Decode(#[from] serde_json::Error),
    #[error("hub.welcome named worker {reported} but this Worker is {expected}")]
    WorkerMismatch {
        reported: WorkerId,
        expected: WorkerId,
    },
    #[error("hub.welcome issued no connection id")]
    NoConnectionId,
}

impl HandshakeError {
    /// A mismatched Worker identity must stop the Worker. Other errors permit reconnect.
    pub fn is_fatal(&self) -> bool {
        matches!(self, Self::WorkerMismatch { .. })
    }
}

/// Connect, send `worker.hello`, and require a valid `hub.welcome` within the lease bound.
///
/// Raw handshake: the caller must validate `hub_url`, bind `credentials` to that origin, and
/// pass a TLS configuration built by the SDK's verified policy. Prefer
/// [`crate::setup::HubEndpoint::connect_and_register`] for third-party construction.
pub async fn connect_and_register(
    hub_url: &str,
    credentials: &protocol::WorkerCredentials,
    tls: &Arc<rustls::ClientConfig>,
    hello: WorkerHelloPayload,
) -> Result<Registered, HandshakeError> {
    let worker_id = &credentials.worker_id;
    let handshake = async {
        let socket = wss::connect(hub_url, &credentials.credential, tls).await?;
        let (mut sink, mut source) = socket.split();
        send_frame(
            &mut sink,
            worker_id,
            WorkerWireKind::WorkerHello,
            None,
            hello,
        )
        .await?;
        let welcome = await_welcome(&mut source).await?;
        validate_welcome(worker_id, &welcome)?;
        Ok(Registered {
            sink,
            source,
            welcome,
        })
    };
    match tokio::time::timeout(Duration::from_millis(LEASE_TTL_MS), handshake).await {
        Ok(result) => result,
        Err(_) => Err(HandshakeError::TimedOut),
    }
}

/// Read frames until `hub.welcome`; a close before it is an error, not a session.
async fn await_welcome(source: &mut HubSource) -> Result<HubWelcomePayload, HandshakeError> {
    loop {
        let Some(envelope) = wss::next(source).await? else {
            return Err(HandshakeError::Closed);
        };
        if envelope.kind == WorkerWireKind::HubWelcome {
            return Ok(serde_json::from_value(envelope.payload)?);
        }
    }
}

/// Reject a welcome that does not name this Worker or carries no connection token.
fn validate_welcome(
    worker_id: &WorkerId,
    welcome: &HubWelcomePayload,
) -> Result<(), HandshakeError> {
    if welcome.worker_id != *worker_id {
        return Err(HandshakeError::WorkerMismatch {
            reported: welcome.worker_id.clone(),
            expected: worker_id.clone(),
        });
    }
    if welcome.connection_id.is_empty() {
        return Err(HandshakeError::NoConnectionId);
    }
    Ok(())
}

/// Build one Worker envelope with a fresh message id and Worker-clock stamp.
pub fn envelope<T>(
    worker_id: &WorkerId,
    kind: WorkerWireKind,
    slot_id: Option<SlotId>,
    payload: T,
) -> WorkerWireEnvelope<T> {
    WorkerWireEnvelope {
        kind,
        message_id: format!("msg_{}", uuid::Uuid::new_v4().simple()),
        worker_id: worker_id.clone(),
        slot_id,
        sent_at_ms: protocol::now_ms(),
        reply_to: None,
        payload,
    }
}

/// Write one typed frame over a split sink.
pub async fn send_frame<T: Serialize>(
    sink: &mut HubSink,
    worker_id: &WorkerId,
    kind: WorkerWireKind,
    slot_id: Option<SlotId>,
    payload: T,
) -> Result<(), WssError> {
    wss::send(sink, &envelope(worker_id, kind, slot_id, payload)).await
}

/// Drive one future to completion while keeping the Hub lease alive.
///
/// This is the shared heartbeat policy for serial work that would otherwise run without the
/// session loop (claim replay and adapter cancellation). The future is pinned and polled
/// repeatedly. Supply bounded work: a failed heartbeat stops further sends but does not
/// cancel an in-flight handoff. The caller supplies the heartbeat body, so this layer
/// never invents runtime facts.
pub async fn heartbeat_while<T>(
    ticker: &mut Interval,
    sink: &mut HubSink,
    worker_id: &WorkerId,
    heartbeat: impl Fn() -> WorkerHeartbeatPayload,
    work: impl Future<Output = T>,
) -> Result<T, WssError> {
    let mut work = std::pin::pin!(work);
    loop {
        tokio::select! {
            // Poll work before even the first (immediately ready) heartbeat.
            biased;
            value = work.as_mut() => return Ok(value),
            _ = ticker.tick() => {
                if let Err(error) = send_frame(
                    sink,
                    worker_id,
                    WorkerWireKind::WorkerHeartbeat,
                    None,
                    heartbeat(),
                )
                .await
                {
                    // Registration can commit off-thread. Dropping its continuation
                    // would leave a durable Task that replay cannot launch.
                    let _ = work.await;
                    return Err(error);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::WorkerId;

    fn welcome(worker: &str, connection: &str) -> HubWelcomePayload {
        HubWelcomePayload {
            worker_id: WorkerId::new(worker).unwrap(),
            connection_id: connection.to_owned(),
            heartbeat_interval_ms: 5_000,
            lease_ttl_ms: 15_000,
        }
    }

    #[test]
    fn a_welcome_naming_another_worker_is_fatal() {
        let error = validate_welcome(
            &WorkerId::new("0000000000000000").unwrap(),
            &welcome("1111111111111111", "conn"),
        )
        .expect_err("a mismatched Worker is refused");
        assert!(
            error.is_fatal(),
            "retrying can never fix an identity mismatch"
        );
    }

    #[test]
    fn a_welcome_without_a_connection_id_is_retryable_not_fatal() {
        let error = validate_welcome(
            &WorkerId::new("0000000000000000").unwrap(),
            &welcome("0000000000000000", ""),
        )
        .expect_err("an empty connection id is refused");
        assert!(!error.is_fatal(), "a malformed welcome may recur");
    }

    #[test]
    fn a_valid_welcome_passes_and_handshake_failures_classify() {
        validate_welcome(
            &WorkerId::new("0000000000000000").unwrap(),
            &welcome("0000000000000000", "conn_1"),
        )
        .expect("a matching welcome with a token is accepted");
        assert!(!HandshakeError::TimedOut.is_fatal());
        assert!(!HandshakeError::Closed.is_fatal());
        assert!(!HandshakeError::Transport(WssError::Credential).is_fatal());
    }

    #[test]
    fn an_envelope_carries_a_fresh_id() {
        let worker = WorkerId::new("0000000000000000").unwrap();
        let first = envelope(&worker, WorkerWireKind::WorkerHeartbeat, None, ());
        let second = envelope(&worker, WorkerWireKind::WorkerHeartbeat, None, ());
        assert_eq!(first.worker_id, worker);
        assert_ne!(first.message_id, second.message_id, "ids never repeat");
    }
}
