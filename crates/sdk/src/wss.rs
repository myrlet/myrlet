//! Authenticated outbound WSS transport to Hub: verified TLS, bearer upgrade request,
//! and bounded Worker frame encode/decode helpers.

use std::future::Future;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use protocol::{WorkerWireEnvelope, MAX_WS_FRAME_BYTES};
use rustls_pki_types::ServerName;
use serde::Serialize;
use serde_json::Value;
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::net::TcpStream;
use tokio_rustls::client::TlsStream;
use tokio_rustls::TlsConnector;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::{Error as SocketError, Message};
use tokio_tungstenite::{client_async_with_config, WebSocketStream};
use tracing::instrument::WithSubscriber;
use url::{Host, Url};

use crate::tls;

/// TCP stream carrying either plaintext (loopback) or verified TLS bytes.
pub enum HubStream {
    Plain(TcpStream),
    Tls(Box<TlsStream<TcpStream>>),
}

impl AsyncRead for HubStream {
    fn poll_read(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_read(context, buffer),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_read(context, buffer),
        }
    }
}

impl AsyncWrite for HubStream {
    fn poll_write(
        self: Pin<&mut Self>,
        context: &mut Context<'_>,
        buffer: &[u8],
    ) -> Poll<io::Result<usize>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_write(context, buffer),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_write(context, buffer),
        }
    }

    fn poll_flush(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_flush(context),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_flush(context),
        }
    }

    fn poll_shutdown(self: Pin<&mut Self>, context: &mut Context<'_>) -> Poll<io::Result<()>> {
        match self.get_mut() {
            Self::Plain(stream) => Pin::new(stream).poll_shutdown(context),
            Self::Tls(stream) => Pin::new(stream.as_mut()).poll_shutdown(context),
        }
    }
}

pub type HubSocket = WebSocketStream<HubStream>;
pub type HubSink = SplitSink<HubSocket, Message>;
pub type HubSource = SplitStream<HubSocket>;

/// Open the authenticated Worker WSS connection. `wss://` always verifies the Hub
/// certificate chain and hostname against `tls`; no insecure path exists.
pub async fn connect(
    hub_url: &str,
    credential: &str,
    tls: &Arc<rustls::ClientConfig>,
) -> Result<HubSocket, WssError> {
    match tokio::time::timeout(
        tls::CONNECT_TIMEOUT,
        connect_without_timeout(hub_url, credential, tls),
    )
    .await
    {
        Ok(result) => result,
        Err(_) => Err(WssError::ConnectTimeout),
    }
}

async fn connect_without_timeout(
    hub_url: &str,
    credential: &str,
    tls: &Arc<rustls::ClientConfig>,
) -> Result<HubSocket, WssError> {
    let (url, target) = prepare_endpoint(hub_url)?;
    let tcp = TcpStream::connect(target.as_str())
        .await
        .map_err(|source| WssError::Connect {
            target: target.clone(),
            source,
        })?;

    let stream = if url.scheme() == "wss" {
        let host = url.host().ok_or_else(|| WssError::Url {
            url: redacted_endpoint(url.as_str()),
            message: "missing host".to_owned(),
        })?;
        let server_name = match host {
            Host::Domain(domain) => ServerName::try_from(domain.to_owned())
                .map_err(|_| WssError::ServerName(domain.to_owned()))?,
            Host::Ipv4(ip) => ServerName::IpAddress(ip.into()),
            Host::Ipv6(ip) => ServerName::IpAddress(ip.into()),
        };
        let connector = TlsConnector::from(Arc::clone(tls));
        let tls_stream = connector
            .connect(server_name, tcp)
            .await
            .map_err(|source| WssError::Connect { target, source })?;
        HubStream::Tls(Box::new(tls_stream))
    } else {
        HubStream::Plain(tcp)
    };

    let mut request = url
        .as_str()
        .into_client_request()
        .map_err(|error| WssError::Handshake(redact_credential(credential, &error.to_string())))?;
    let mut bearer =
        HeaderValue::from_str(&format!("Bearer {credential}")).map_err(|_| WssError::Credential)?;
    bearer.set_sensitive(true);
    request.headers_mut().insert("Authorization", bearer);
    // Bound the receive transport to the same cap the protocol checks, so the library never
    // buffers a default 64 MiB message before the Worker can reject it.
    let config = WebSocketConfig {
        max_message_size: Some(MAX_WS_FRAME_BYTES),
        max_frame_size: Some(MAX_WS_FRAME_BYTES),
        ..WebSocketConfig::default()
    };
    // tungstenite traces the serialized request (including Authorization) and raw
    // frames (including the welcome token). Header sensitivity alone cannot redact
    // wire bytes. Silence only the I/O polls, not the caller or other runtime tasks.
    let (socket, _response) = client_async_with_config(request, stream, Some(config))
        .with_subscriber(tracing::Dispatch::none())
        .await
        .map_err(|error| WssError::Handshake(redact_credential(credential, &error.to_string())))?;
    Ok(socket)
}

/// Normalize the Hub base URL into a dial target.
///
/// `wss://` is the only TLS scheme and `ws://` is the only plaintext scheme. Userinfo,
/// a query, or a fragment is rejected without copying those parts into the error.
fn prepare_endpoint(hub_url: &str) -> Result<(Url, String), WssError> {
    let ws_url = tls::hub_ws_url(hub_url)?;
    let url = Url::parse(&ws_url).map_err(|error| WssError::Url {
        url: redacted_endpoint(&ws_url),
        message: error.to_string(),
    })?;
    if !matches!(url.scheme(), "ws" | "wss")
        || !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err(WssError::Url {
            url: redacted_endpoint(url.as_str()),
            message: "expected a ws or wss Hub URL without credentials, query, or fragment"
                .to_owned(),
        });
    }
    let target = dial_target(&url)?;
    Ok((url, target))
}

/// `host:port` for `TcpStream::connect`. IPv6 literals stay bracketed.
fn dial_target(url: &Url) -> Result<String, WssError> {
    let port = url.port_or_known_default().ok_or_else(|| WssError::Url {
        url: redacted_endpoint(url.as_str()),
        message: "missing port".to_owned(),
    })?;
    let host = url.host().ok_or_else(|| WssError::Url {
        url: redacted_endpoint(url.as_str()),
        message: "missing host".to_owned(),
    })?;
    Ok(format!("{host}:{port}"))
}

/// Scheme, host, and port only. Never the userinfo, query, fragment, or path.
fn redacted_endpoint(raw: &str) -> String {
    let Ok(url) = Url::parse(raw) else {
        return String::new();
    };
    match (url.scheme(), url.host_str(), url.port_or_known_default()) {
        (scheme, Some(host), Some(port)) if scheme == "ws" || scheme == "wss" => {
            format!("{scheme}://{host}:{port}")
        }
        _ => String::new(),
    }
}

fn redact_credential(credential: &str, message: &str) -> String {
    if credential.len() >= 8 && message.contains(credential) {
        message.replace(credential, "[redacted]")
    } else {
        message.to_owned()
    }
}

fn check_frame_size(text: &str) -> Result<(), WssError> {
    if text.len() > MAX_WS_FRAME_BYTES {
        return Err(WssError::FrameTooLarge(text.len()));
    }
    Ok(())
}

fn encode<T: Serialize>(envelope: &WorkerWireEnvelope<T>) -> Result<Message, WssError> {
    let text = serde_json::to_string(envelope).map_err(WssError::Encode)?;
    check_frame_size(&text)?;
    Ok(Message::Text(text))
}

fn decode(text: &str) -> Result<WorkerWireEnvelope<Value>, WssError> {
    check_frame_size(text)?;
    serde_json::from_str(text).map_err(WssError::Decode)
}

/// Keep raw payloads out of traces for the entire write, including the final flush.
async fn bounded_write(
    write: impl Future<Output = Result<(), SocketError>>,
    budget: Duration,
    timeout_reason: &'static str,
) -> Result<(), WssError> {
    tokio::time::timeout(budget, write.with_subscriber(tracing::Dispatch::none()))
        .await
        .map_err(|_| WssError::Transport(timeout_reason.into()))?
        .map_err(|error| WssError::Transport(error.to_string()))
}

/// Send one envelope over a split sink. The session cannot poll its lease timer
/// during a write, so a stalled peer must end the session. Discard the sink on
/// timeout: a partial write is not proof that the frame was not delivered.
pub async fn send<T: Serialize>(
    sink: &mut HubSink,
    envelope: &WorkerWireEnvelope<T>,
) -> Result<(), WssError> {
    bounded_write(
        sink.send(encode(envelope)?),
        Duration::from_millis(protocol::LEASE_TTL_MS),
        "worker frame write timed out",
    )
    .await
}

/// Flush the final envelope and close within one best-effort shutdown budget.
/// Consume the sink: a timeout may leave a partially written frame.
pub async fn send_and_close<T: Serialize>(
    mut sink: HubSink,
    envelope: &WorkerWireEnvelope<T>,
    budget: Duration,
) -> Result<(), WssError> {
    let frame = encode(envelope)?;
    let close = async {
        sink.feed(frame).await?;
        sink.close().await
    };
    bounded_write(close, budget, "worker session close timed out").await
}

/// Read the next envelope, skipping control frames. `None` means the stream closed.
pub async fn next(source: &mut HubSource) -> Result<Option<WorkerWireEnvelope<Value>>, WssError> {
    loop {
        match source
            .next()
            .with_subscriber(tracing::Dispatch::none())
            .await
        {
            Some(Ok(Message::Text(text))) => return decode(&text).map(Some),
            Some(Ok(Message::Close(_))) | None => return Ok(None),
            // Binary, ping and pong carry no protocol envelope and cannot renew a lease.
            Some(Ok(_)) => continue,
            Some(Err(error)) => return Err(WssError::Transport(error.to_string())),
        }
    }
}

/// Failure to connect, frame, or carry the Worker WSS channel.
#[derive(Debug, thiserror::Error)]
pub enum WssError {
    #[error(transparent)]
    Tls(#[from] tls::TlsError),
    #[error("Hub WSS URL {url:?} is unusable: {message}")]
    Url { url: String, message: String },
    #[error("cannot connect to {target}: {source}")]
    Connect {
        target: String,
        #[source]
        source: std::io::Error,
    },
    #[error("Hub WSS connection timed out")]
    ConnectTimeout,
    #[error("Hub host {0:?} is not a valid DNS name")]
    ServerName(String),
    #[error("Worker credential is not a valid bearer header value")]
    Credential,
    #[error("WSS handshake failed: {0}")]
    Handshake(String),
    #[error("WSS transport failed: {0}")]
    Transport(String),
    #[error("frame exceeds the 512 KiB cap (got {0} bytes)")]
    FrameTooLarge(usize),
    #[error("frame is not a UTF-8 JSON document: {0}")]
    Frame(String),
    #[error("frame is not a valid Worker envelope")]
    Decode(#[source] serde_json::Error),
    #[error("frame could not be encoded")]
    Encode(#[source] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use protocol::WorkerWireKind;
    use serde_json::json;

    fn envelope_text() -> String {
        serde_json::to_string(&json!({
            "kind": "hub.welcome",
            "messageId": "msg_test",
            "workerId": "0000000000000000",
            "sentAtMs": 1,
            "payload": {
                "workerId": "0000000000000000",
                "connectionId": "conn_test",
                "heartbeatIntervalMs": 5_000,
                "leaseTtlMs": protocol::LEASE_TTL_MS,
            },
        }))
        .expect("test envelope json")
    }

    #[test]
    fn credential_urls_fail_closed_without_echoing_userinfo() {
        let error = prepare_endpoint(
            "https://creduser-zz:supersecret-token@hub.example/base?token=querysecret",
        )
        .expect_err("userinfo must not reach the dialer");
        let text = error.to_string();
        assert!(!text.contains("supersecret-token"), "{text}");
        assert!(!text.contains("creduser-zz"), "{text}");
        assert!(!text.contains("querysecret"), "{text}");
        assert!(text.contains("without credentials"), "{text}");
    }

    #[test]
    fn ipv6_dial_targets_stay_bracketed() {
        let url = Url::parse("wss://[::1]/v1/worker/connect").expect("ipv6 url");
        assert_eq!(dial_target(&url).expect("target"), "[::1]:443");
        let mapped = Url::parse("ws://[::ffff:127.0.0.1]:4140/v1/worker/connect").expect("url");
        let target = dial_target(&mapped).expect("target");
        assert!(
            target.starts_with('[') && target.ends_with("]:4140"),
            "{target}"
        );
    }

    #[test]
    fn text_frames_over_the_cap_are_rejected_before_json_parse() {
        let oversized = "{".repeat(MAX_WS_FRAME_BYTES + 1);
        assert!(matches!(
            decode(&oversized),
            Err(WssError::FrameTooLarge(size)) if size == MAX_WS_FRAME_BYTES + 1
        ));
        let at_cap = " ".repeat(MAX_WS_FRAME_BYTES);
        assert!(matches!(decode(&at_cap), Err(WssError::Decode(_))));
    }

    #[test]
    fn handshake_errors_do_not_keep_the_bearer_credential() {
        let credential = "supersecret-token";
        let message = format!("HTTP error while sending Bearer {credential} to the hub");
        let redacted = redact_credential(credential, &message);
        assert!(!redacted.contains(credential), "{redacted}");
        assert!(redacted.contains("[redacted]"));
    }

    #[tokio::test]
    async fn a_hanging_upgrade_hits_the_connect_timeout_under_paused_time() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind the stalled listener");
        let address = listener.local_addr().expect("listener address");
        let stalled = tokio::spawn(async move {
            let (_stream, _peer) = listener.accept().await.expect("accept the connection");
            std::future::pending::<()>().await;
        });
        let tls = crate::tls::build_tls_config(None).expect("TLS config");

        tokio::time::pause();
        let result = connect(&format!("http://{address}"), "credential", &tls).await;

        match result {
            Err(WssError::ConnectTimeout) => {}
            Err(error) => panic!("expected a connection timeout, got {error:?}"),
            Ok(_) => panic!("the stalled upgrade unexpectedly completed"),
        }
        stalled.abort();
    }

    #[tokio::test]
    async fn only_text_reaches_the_session_and_close_ends_the_stream() {
        use tokio_tungstenite::tungstenite::protocol::Role;

        let (client, peer) = socket_pair().await;
        let (_, mut source) = client.split();
        let mut server =
            HubSocket::from_raw_socket(HubStream::Plain(peer), Role::Server, None).await;
        let text = envelope_text();
        for message in [
            Message::Binary(text.clone().into_bytes()),
            Message::Binary(vec![0xff, 0xfe]),
            Message::Ping(Vec::new()),
            Message::Pong(b"not JSON".to_vec()),
            Message::Text(text),
            Message::Close(None),
        ] {
            server.send(message).await.unwrap();
        }
        assert_eq!(
            next(&mut source).await.unwrap().unwrap().kind,
            WorkerWireKind::HubWelcome
        );
        // The TCP peer stays open, so waiting for EOF instead of Close would hang.
        assert!(
            tokio::time::timeout(Duration::from_secs(1), next(&mut source))
                .await
                .unwrap()
                .unwrap()
                .is_none()
        );
    }

    async fn socket_pair() -> (HubSocket, TcpStream) {
        use tokio::net::TcpSocket;
        use tokio_tungstenite::tungstenite::protocol::Role;

        // Keep the peer open without reading. A single valid frame exceeds both buffers.
        let server = TcpSocket::new_v4().unwrap();
        server.set_recv_buffer_size(4096).unwrap();
        server.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let listener = server.listen(1).unwrap();
        let client = TcpSocket::new_v4().unwrap();
        client.set_send_buffer_size(4096).unwrap();
        let stream = client
            .connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (peer, _) = listener.accept().await.unwrap();
        let socket = HubSocket::from_raw_socket(HubStream::Plain(stream), Role::Client, None).await;
        (socket, peer)
    }

    async fn stalled_peer() -> (HubSink, TcpStream) {
        let (socket, peer) = socket_pair().await;
        (socket.split().0, peer)
    }

    #[tokio::test]
    async fn stalled_worker_write_cannot_hold_the_session_past_a_lease() {
        let (mut sink, _peer) = stalled_peer().await;
        let mut frame: WorkerWireEnvelope<Value> = serde_json::from_str(&envelope_text()).unwrap();
        frame.payload = json!("x".repeat(MAX_WS_FRAME_BYTES / 2));

        tokio::time::pause();
        let lease = Duration::from_millis(protocol::LEASE_TTL_MS);
        let result = tokio::time::timeout(lease * 2, send(&mut sink, &frame))
            .await
            .expect("a stalled write must yield to reconnect");
        assert!(matches!(result, Err(WssError::Transport(_))));
    }

    #[tokio::test]
    async fn a_responsive_peer_receives_bye_before_the_close_frame() {
        use tokio_tungstenite::tungstenite::protocol::Role;
        let (sink, peer) = stalled_peer().await;
        let mut reader =
            HubSocket::from_raw_socket(HubStream::Plain(peer), Role::Server, None).await;
        let bye = crate::session::envelope(
            &protocol::WorkerId::new("0000000000000000").unwrap(),
            WorkerWireKind::WorkerBye,
            None,
            protocol::WorkerByePayload { reason: None },
        );
        send_and_close(sink, &bye, Duration::from_secs(1))
            .await
            .unwrap();
        let frame = reader.next().await.unwrap().unwrap();
        assert_eq!(
            decode(frame.to_text().unwrap()).unwrap().kind,
            WorkerWireKind::WorkerBye
        );
        assert!(matches!(reader.next().await, Some(Ok(Message::Close(_)))));
    }

    #[tokio::test]
    async fn a_stalled_close_yields_to_local_shutdown_before_the_lease_expires() {
        let (sink, _peer) = stalled_peer().await;
        let mut frame: WorkerWireEnvelope<Value> = serde_json::from_str(&envelope_text()).unwrap();
        frame.payload = json!("x".repeat(MAX_WS_FRAME_BYTES / 2));
        tokio::time::pause();
        let budget = Duration::from_millis(100);
        let result = tokio::time::timeout(budget * 2, send_and_close(sink, &frame, budget))
            .await
            .expect("a stuck close must not prevent local drain");
        assert!(matches!(result, Err(WssError::Transport(error)) if error.contains("timed out")));
    }

    #[tokio::test]
    async fn failed_heartbeat_finishes_in_flight_work_before_reconnecting() {
        use tokio::time::{interval_at, Instant};

        let (mut sink, _peer) = stalled_peer().await;
        tokio::time::pause();
        let lease = Duration::from_millis(protocol::LEASE_TTL_MS);
        let mut ticker = interval_at(Instant::now() + Duration::from_secs(1), lease);
        let mut completed = false;
        let work = async {
            // Registration started before the tick, but its continuation is due
            // after the heartbeat times out. Dropping it would skip launch.
            tokio::time::sleep(lease + Duration::from_secs(2)).await;
            completed = true;
        };
        let worker = protocol::WorkerId::new("0000000000000000").unwrap();
        let heartbeat = || protocol::WorkerHeartbeatPayload {
            live_task_ids: vec![protocol::TaskId::new("0000000000000000").unwrap(); 16_384],
            ..Default::default()
        };
        let result =
            crate::session::heartbeat_while(&mut ticker, &mut sink, &worker, heartbeat, work).await;
        assert!(matches!(result, Err(WssError::Transport(_))));
        assert!(completed, "heartbeat failure cancelled the handoff");
    }
}
