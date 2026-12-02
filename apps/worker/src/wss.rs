//! Authenticated outbound WSS transport to Hub: verified TLS, bearer upgrade request,
//! and bounded `myrlet.worker/1` frame encode/decode helpers.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use futures::stream::{SplitSink, SplitStream};
use futures::{SinkExt, StreamExt};
use myrlet_protocol::{WorkerWireEnvelope, MAX_WS_FRAME_BYTES, WORKER_PROTOCOL_VERSION};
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
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{client_async_with_config, WebSocketStream};
use url::{Host, Url};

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
    let ws_url = crate::tls::hub_ws_url(hub_url)?;
    let url = Url::parse(&ws_url).map_err(|error| WssError::Url {
        url: ws_url.clone(),
        message: error.to_string(),
    })?;
    let port = url.port_or_known_default().ok_or_else(|| WssError::Url {
        url: ws_url.clone(),
        message: "missing port".to_owned(),
    })?;
    let host = url.host().ok_or_else(|| WssError::Url {
        url: ws_url.clone(),
        message: "missing host".to_owned(),
    })?;
    let target = format!("{host}:{port}");
    let tcp = TcpStream::connect(target.as_str())
        .await
        .map_err(|source| WssError::Connect {
            target: target.clone(),
            source,
        })?;

    let stream = if url.scheme() == "wss" {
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

    let mut request = ws_url
        .as_str()
        .into_client_request()
        .map_err(|error| WssError::Handshake(error.to_string()))?;
    let bearer =
        HeaderValue::from_str(&format!("Bearer {credential}")).map_err(|_| WssError::Credential)?;
    request.headers_mut().insert("Authorization", bearer);
    // Bound the receive transport to the same cap the protocol checks, so the library never
    // buffers a default 64 MiB message before the Worker can reject it.
    let config = WebSocketConfig {
        max_message_size: Some(MAX_WS_FRAME_BYTES),
        max_frame_size: Some(MAX_WS_FRAME_BYTES),
        ..WebSocketConfig::default()
    };
    let (socket, _response) = client_async_with_config(request, stream, Some(config))
        .await
        .map_err(|error| WssError::Handshake(error.to_string()))?;
    Ok(socket)
}

/// Serialize one envelope, enforcing the protocol version and the frame cap.
pub fn encode<T: Serialize>(envelope: &WorkerWireEnvelope<T>) -> Result<Message, WssError> {
    if envelope.v != WORKER_PROTOCOL_VERSION {
        return Err(WssError::Protocol(envelope.v.clone()));
    }
    let text = serde_json::to_string(envelope).map_err(WssError::Encode)?;
    if text.len() > MAX_WS_FRAME_BYTES {
        return Err(WssError::FrameTooLarge(text.len()));
    }
    Ok(Message::Text(text))
}

/// Decode one inbound frame; control frames and non-JSON message forms yield `None`.
///
/// V1 carries every frame as a JSON document in a **text** message; binary is not a frame
/// form in the contract. Ignoring binary here matches the Hub, which also ignores non-text
/// messages instead of treating them as envelopes.
pub fn decode(message: Message) -> Result<Option<WorkerWireEnvelope<Value>>, WssError> {
    let text = match message {
        Message::Text(text) => text,
        Message::Binary(_) => return Ok(None),
        _ => return Ok(None),
    };
    if text.len() > MAX_WS_FRAME_BYTES {
        return Err(WssError::FrameTooLarge(text.len()));
    }
    let envelope: WorkerWireEnvelope<Value> =
        serde_json::from_str(&text).map_err(WssError::Decode)?;
    if envelope.v != WORKER_PROTOCOL_VERSION {
        return Err(WssError::Protocol(envelope.v));
    }
    Ok(Some(envelope))
}

/// Send one envelope over a split sink.
pub async fn send<T: Serialize>(
    sink: &mut HubSink,
    envelope: &WorkerWireEnvelope<T>,
) -> Result<(), WssError> {
    sink.send(encode(envelope)?)
        .await
        .map_err(|error| WssError::Transport(error.to_string()))
}

/// Read the next envelope, skipping control frames. `None` means the stream closed.
pub async fn next(source: &mut HubSource) -> Result<Option<WorkerWireEnvelope<Value>>, WssError> {
    loop {
        match source.next().await {
            Some(Ok(message)) => {
                let closed = matches!(&message, Message::Close(_));
                if let Some(envelope) = decode(message)? {
                    return Ok(Some(envelope));
                }
                if closed {
                    return Ok(None);
                }
            }
            Some(Err(error)) => return Err(WssError::Transport(error.to_string())),
            None => return Ok(None),
        }
    }
}

/// Failure to connect, frame, or carry the Worker WSS channel.
#[derive(Debug, thiserror::Error)]
pub enum WssError {
    #[error(transparent)]
    Tls(#[from] crate::tls::TlsError),
    #[error("Hub WSS URL {url:?} is unusable: {message}")]
    Url { url: String, message: String },
    #[error("cannot connect to {target}: {source}")]
    Connect {
        target: String,
        #[source]
        source: std::io::Error,
    },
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
    #[error("frame does not use myrlet.worker/1 (got {0:?})")]
    Protocol(String),
    #[error("frame is not a valid myrlet.worker/1 envelope")]
    Decode(#[source] serde_json::Error),
    #[error("frame could not be encoded")]
    Encode(#[source] serde_json::Error),
}

#[cfg(test)]
mod tests {
    use super::*;
    use myrlet_protocol::WorkerWireKind;
    use serde_json::json;

    fn envelope_text() -> String {
        serde_json::to_string(&json!({
            "v": WORKER_PROTOCOL_VERSION,
            "kind": "hub.welcome",
            "messageId": "msg_test",
            "workerId": "wkr_000000000000",
            "sentAtMs": 1,
            "payload": {
                "hubId": "hub_test",
                "workerId": "wkr_000000000000",
                "connectionId": "conn_test",
                "heartbeatIntervalMs": 5_000,
                "leaseTtlMs": 20_000,
            },
        }))
        .expect("test envelope json")
    }

    #[test]
    fn text_messages_carry_the_v1_envelope() {
        let decoded = decode(Message::Text(envelope_text()))
            .expect("a text frame is valid")
            .expect("a text frame is an envelope");
        assert_eq!(decoded.kind, WorkerWireKind::HubWelcome);
    }

    #[test]
    fn binary_messages_are_not_a_v1_frame_form() {
        // A binary body is not a contract frame, even when its bytes happen to be valid JSON.
        assert!(decode(Message::Binary(envelope_text().into_bytes()))
            .expect("binary is ignored, not rejected")
            .is_none());
        assert!(decode(Message::Binary(vec![0xff, 0xfe]))
            .expect("invalid binary bytes are ignored")
            .is_none());
    }

    #[test]
    fn control_messages_are_not_envelopes() {
        assert!(decode(Message::Ping(Vec::new().into()))
            .expect("ping is not an error")
            .is_none());
        assert!(decode(Message::Close(None))
            .expect("close is not an error")
            .is_none());
    }
}
