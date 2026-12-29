use super::*;

#[derive(Clone, Default)]
struct Seen(Arc<Mutex<Option<String>>>);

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
