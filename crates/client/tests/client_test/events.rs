use super::*;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Duration;

#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Option<String>>>);

struct RawSseServer {
    address: std::net::SocketAddr,
    commands: Option<Sender<Vec<u8>>>,
    acknowledgements: Receiver<()>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl RawSseServer {
    fn start(first: Vec<u8>) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind raw SSE listener");
        let address = listener.local_addr().expect("raw SSE address");
        let (commands, command_rx) = mpsc::channel::<Vec<u8>>();
        let (acknowledgements_tx, acknowledgements) = mpsc::channel::<()>();
        let thread = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept raw SSE client");
            let mut request = Vec::new();
            while !request.windows(4).any(|window| window == b"\r\n\r\n") {
                let mut buffer = [0_u8; 512];
                let read = stream.read(&mut buffer).expect("read SSE request");
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&buffer[..read]);
            }
            stream
                .write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                )
                .expect("write SSE headers");
            stream.write_all(&first).expect("write first SSE event");
            stream.flush().expect("flush SSE headers and first event");
            while let Ok(chunk) = command_rx.recv() {
                if stream.write_all(&chunk).is_err() || stream.flush().is_err() {
                    break;
                }
                let _ = acknowledgements_tx.send(());
            }
        });
        Self {
            address,
            commands: Some(commands),
            acknowledgements,
            thread: Some(thread),
        }
    }

    fn send(&self, bytes: Vec<u8>) {
        self.commands
            .as_ref()
            .expect("raw SSE server is running")
            .send(bytes)
            .expect("queue SSE chunk");
        self.acknowledgements
            .recv()
            .expect("raw SSE server wrote the chunk");
    }
}

impl Drop for RawSseServer {
    fn drop(&mut self) {
        self.commands.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn event_bytes(seq: u64) -> Vec<u8> {
    let data = json!({
        "kind": "task.status_changed",
        "createdAtMs": seq,
        "payload": {},
        "eventSeq": seq,
        "epochId": "epoch-1",
    });
    format!("id: {seq}\nevent: task.status_changed\ndata: {data}\n\n").into_bytes()
}

async fn events(State(seen): State<Seen>, headers: HeaderMap) -> Response {
    let last_event_id = headers
        .get("last-event-id")
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    *seen.0.lock().unwrap() = last_event_id;

    let data = r#"{"kind":"task.status_changed","createdAtMs":123,"payload":{"title":"héllo ✓"},"eventSeq":7,"epochId":"epoch-1"}"#;
    let body = format!("id: 43\nevent: task.status_changed\ndata: {data}\n\n").into_bytes();
    // Split inside a multi-byte UTF-8 character so chunks never align to char boundaries.
    let split = body.iter().position(|byte| *byte == 0xc3).unwrap() + 1;
    let chunks = vec![
        body[..split].to_vec(),
        body[split..split + 3].to_vec(),
        body[split + 3..].to_vec(),
    ];
    let stream = futures::stream::iter(chunks).then(|chunk| async move {
        // Give the server a chance to flush each partial frame.
        tokio::task::yield_now().await;
        Ok::<Vec<u8>, std::io::Error>(chunk)
    });

    Response::builder()
        .status(StatusCode::OK)
        .header("content-type", "text/event-stream")
        .body(Body::from_stream(stream))
        .unwrap()
}

#[tokio::test]
async fn open_events_streams_fragmented_utf8_without_a_cursor() {
    let seen = Seen::default();
    let app = Router::new()
        .route("/v1/events", get(events))
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let mut stream = client.open_events(None, None).await.unwrap();
    let event = stream.next().await.unwrap().unwrap();
    assert_eq!(event.kind, "task.status_changed");
    assert_eq!(event.payload["title"], "héllo ✓");
    assert!(stream.next().await.is_none());
    assert_eq!(seen.0.lock().unwrap().as_deref(), None);
}

#[tokio::test]
async fn a_single_chunk_with_many_events_is_not_rejected() {
    let app = Router::new().route(
        "/v1/events",
        get(|| async {
            let mut body = String::new();
            for seq in 1..=300u64 {
                let data = format!(
                    r#"{{"kind":"task.status_changed","createdAtMs":{seq},"payload":{{}},"eventSeq":{seq},"epochId":"epoch-1"}}"#
                );
                body.push_str(&format!(
                    "id: {seq}\nevent: task.status_changed\ndata: {data}\n\n"
                ));
            }
            // One transport chunk carrying every frame; chunking must not bound the page.
            let stream =
                futures::stream::iter(vec![Ok::<Vec<u8>, std::io::Error>(body.into_bytes())]);
            Response::builder()
                .status(StatusCode::OK)
                .header("content-type", "text/event-stream")
                .body(Body::from_stream(stream))
                .unwrap()
        }),
    );
    let client = admin_client(app).await;

    let mut stream = client.open_events(None, None).await.unwrap();
    let mut count = 0;
    while let Some(item) = stream.next().await {
        item.expect("a large single chunk must stream without a frame-count cap");
        count += 1;
    }
    assert_eq!(count, 300);
}

#[tokio::test]
async fn sse_stream_transport_errors_never_echo_the_request_url() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind raw SSE listener");
    let address = listener.local_addr().expect("SSE address");
    let server = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.expect("accept SSE client");
        let mut request = [0_u8; 512];
        let _ = stream.read(&mut request).await;
        let _ = stream
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 100\r\nConnection: close\r\n\r\ndata: partial\n",
            )
            .await;
        let _ = stream.shutdown().await;
    });
    let client = Client::new(format!("http://{address}"), "secret-token").unwrap();
    let mut stream = client
        .open_events(None, None)
        .await
        .expect("SSE handshake succeeds");
    let error = stream
        .next()
        .await
        .expect("the truncated stream yields an error")
        .expect_err("the body cannot complete cleanly");
    assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    let text = error.to_string();
    assert!(!text.contains("http://"), "{text}");
    assert!(!text.contains(&address.to_string()), "{text}");
    server.abort();
}

#[tokio::test]
async fn sse_chunk_idle_timeout_is_retryable_without_capping_total_stream_lifetime() {
    let server = RawSseServer::start(event_bytes(1));
    let client = Client::new(format!("http://{}", server.address), "secret-token").unwrap();
    let mut stream = client
        .open_events(None, None)
        .await
        .expect("SSE handshake succeeds");
    assert_eq!(stream.next().await.unwrap().unwrap().event_seq, 1);

    tokio::time::pause();
    let started = tokio::time::Instant::now();
    for seq in [2, 3] {
        tokio::time::advance(Duration::from_secs(20)).await;
        server.send(event_bytes(seq));
        let event = stream
            .next()
            .await
            .expect("the stream stays open after each chunk")
            .expect("a chunk resets the idle timeout");
        assert_eq!(event.event_seq, seq);
    }
    assert!(
        started.elapsed() >= Duration::from_secs(40),
        "the stream must survive longer than one request-timeout interval"
    );

    let error = stream
        .next()
        .await
        .expect("a stalled stream yields an error")
        .expect_err("an idle chunk must time out");
    assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    assert!(error.is_retryable());
    let text = error.to_string();
    assert!(text.contains("timed out"), "{text}");
    assert!(!text.contains("http://"), "{text}");
    assert!(!text.contains(&server.address.to_string()), "{text}");
    assert!(stream.next().await.is_none());
}

#[tokio::test]
async fn sse_stalled_chunk_times_out_as_a_retryable_transport_error() {
    let server = RawSseServer::start(event_bytes(1));
    let client = Client::new(format!("http://{}", server.address), "secret-token").unwrap();
    let mut stream = client
        .open_events(None, None)
        .await
        .expect("SSE handshake succeeds");
    assert_eq!(stream.next().await.unwrap().unwrap().event_seq, 1);

    tokio::time::pause();
    let error = stream
        .next()
        .await
        .expect("a stalled stream yields an error")
        .expect_err("an idle chunk must time out");
    assert!(matches!(error, ClientError::Transport(_)), "{error:?}");
    assert!(error.is_retryable());
    assert!(error.to_string().contains("timed out"), "{error}");
}
