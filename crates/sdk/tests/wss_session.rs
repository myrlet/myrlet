//! Wire-level coverage for the SDK's Worker WSS session lifecycle.
//!
//! These scenarios use loopback `ws://` so they exercise the real WebSocket transport and frame
//! helpers without an external process. Verified TLS and custom-CA behavior live in `wss_tls.rs`.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use protocol::{
    CancelState, ExecutorKind, HubWelcomePayload, OsFamily, TaskCancelPayload,
    TaskCancelledAckPayload, TaskCancelledPayload, TaskId, WorkerByePayload, WorkerCredentials,
    WorkerHeartbeatPayload, WorkerHelloPayload, WorkerId, WorkerInventory, WorkerWireEnvelope,
    WorkerWireKind, LEASE_TTL_MS, MAX_WS_FRAME_BYTES,
};
use serde_json::Value;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::time::{interval_at, Instant};
use tokio_tungstenite::tungstenite::handshake::server::{
    Callback, ErrorResponse, Request, Response,
};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{accept_hdr_async, WebSocketStream};
use worker_sdk::session::{self, HandshakeError, Registered};
use worker_sdk::tls::build_tls_config;
use worker_sdk::wss::{self, WssError};

const CREDENTIAL: &str = "session-test-credential";
const CONNECT_PATH: &str = "/v1/worker/connect";
const WORKER_ID: &str = "0000000000000001";
const TASK_A: &str = "0000000000000011";
const TASK_B: &str = "0000000000000012";

fn credentials() -> WorkerCredentials {
    WorkerCredentials {
        worker_id: WorkerId::new(WORKER_ID).unwrap(),
        credential: CREDENTIAL.to_owned(),
    }
}

fn hello_payload() -> WorkerHelloPayload {
    WorkerHelloPayload {
        inventory: WorkerInventory {
            slots: 2,
            capabilities: vec!["docker".to_owned()],
            executors: vec![ExecutorKind::Codex.into()],
            os_family: Some(OsFamily::Linux),
        },
        retained_task_ids: vec![TaskId::new(TASK_A).unwrap(), TaskId::new(TASK_B).unwrap()],
    }
}

fn welcome_payload() -> HubWelcomePayload {
    HubWelcomePayload {
        worker_id: WorkerId::new(WORKER_ID).unwrap(),
        connection_id: "conn_session_test".to_owned(),
        heartbeat_interval_ms: 5_000,
        lease_ttl_ms: LEASE_TTL_MS,
    }
}

fn frame<T>(kind: WorkerWireKind, worker_id: WorkerId, payload: T) -> WorkerWireEnvelope<T> {
    WorkerWireEnvelope {
        kind,
        message_id: "msg_mock_hub".to_owned(),
        worker_id,
        slot_id: None,
        sent_at_ms: 0,
        reply_to: None,
        payload,
    }
}

async fn accept_authorized(listener: &TcpListener) -> WebSocketStream<TcpStream> {
    let (stream, _) = listener.accept().await.expect("accept loopback connection");
    accept_hdr_async(stream, Authorize)
        .await
        .expect("accept authenticated WebSocket upgrade")
}

struct Authorize;

impl Callback for Authorize {
    fn on_request(self, request: &Request, response: Response) -> Result<Response, ErrorResponse> {
        let authorization = request
            .headers()
            .get("authorization")
            .and_then(|value| value.to_str().ok());
        if request.uri().path() == CONNECT_PATH
            && authorization == Some(format!("Bearer {CREDENTIAL}").as_str())
        {
            return Ok(response);
        }
        let mut denied = ErrorResponse::new(Some("wrong worker credential".to_owned()));
        *denied.status_mut() = StatusCode::UNAUTHORIZED;
        Err(denied)
    }
}

async fn read_envelope(socket: &mut WebSocketStream<TcpStream>) -> WorkerWireEnvelope<Value> {
    loop {
        let message = socket
            .next()
            .await
            .expect("mock Hub socket ended")
            .expect("mock Hub socket failed");
        if let Message::Text(text) = message {
            return serde_json::from_str(&text).expect("decode Worker envelope");
        }
    }
}

async fn send_envelope<T: serde::Serialize>(
    socket: &mut WebSocketStream<TcpStream>,
    envelope: &WorkerWireEnvelope<T>,
) {
    let text = serde_json::to_string(envelope).expect("encode Hub envelope");
    socket
        .send(Message::Text(text))
        .await
        .expect("send Hub envelope");
}

#[tokio::test]
async fn registration_replays_retained_task_ids_and_round_trips_cancel_ack() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let worker_id = credentials().worker_id;
    let hello = hello_payload();
    hello.inventory.validate().expect("valid test inventory");

    let server_worker_id = worker_id.clone();
    let server = tokio::spawn(async move {
        let mut socket = accept_authorized(&listener).await;
        let hello_frame = read_envelope(&mut socket).await;
        assert_eq!(hello_frame.kind, WorkerWireKind::WorkerHello);
        assert_eq!(hello_frame.worker_id, server_worker_id);

        send_envelope(
            &mut socket,
            &frame(
                WorkerWireKind::HubWelcome,
                server_worker_id.clone(),
                welcome_payload(),
            ),
        )
        .await;
        send_envelope(
            &mut socket,
            &frame(
                WorkerWireKind::TaskCancel,
                server_worker_id.clone(),
                TaskCancelPayload {
                    task_id: TaskId::new(TASK_A).unwrap(),
                    reason: Some("replay retained cancellation".to_owned()),
                },
            ),
        )
        .await;

        let cancelled_frame = read_envelope(&mut socket).await;
        assert_eq!(cancelled_frame.kind, WorkerWireKind::TaskCancelled);
        assert_eq!(cancelled_frame.worker_id, server_worker_id);
        let cancelled: TaskCancelledPayload =
            serde_json::from_value(cancelled_frame.payload).expect("decode task.cancelled");
        send_envelope(
            &mut socket,
            &frame(
                WorkerWireKind::TaskCancelledAck,
                server_worker_id.clone(),
                TaskCancelledAckPayload {
                    task_id: cancelled.task_id.clone(),
                    recorded: true,
                },
            ),
        )
        .await;

        let bye = read_envelope(&mut socket).await;
        assert_eq!(bye.kind, WorkerWireKind::WorkerBye);
        (hello_frame, cancelled)
    });

    let tls = build_tls_config(None).unwrap();
    let registered = session::connect_and_register(
        &format!("http://{address}"),
        &credentials(),
        &tls,
        hello.clone(),
    )
    .await
    .expect("register Worker over loopback WSS");
    assert_eq!(registered.welcome, welcome_payload());

    let Registered {
        mut sink,
        mut source,
        ..
    } = registered;
    let cancel_frame = wss::next(&mut source)
        .await
        .expect("read replayed task.cancel")
        .expect("Hub sent task.cancel before closing");
    assert_eq!(cancel_frame.worker_id, worker_id);
    let cancel: TaskCancelPayload =
        serde_json::from_value(cancel_frame.payload).expect("decode replayed task.cancel");
    assert_eq!(cancel.task_id, TaskId::new(TASK_A).unwrap());

    let cancelled = TaskCancelledPayload {
        task_id: cancel.task_id,
        state: CancelState::Confirmed,
        reason: Some("confirmed by loopback Worker".to_owned()),
    };
    session::send_frame(
        &mut sink,
        &worker_id,
        WorkerWireKind::TaskCancelled,
        None,
        cancelled.clone(),
    )
    .await
    .expect("send task.cancelled");

    let ack_frame = wss::next(&mut source)
        .await
        .expect("read task.cancelled_ack")
        .expect("Hub sent task.cancelled_ack before closing");
    assert_eq!(ack_frame.kind, WorkerWireKind::TaskCancelledAck);
    let ack: TaskCancelledAckPayload =
        serde_json::from_value(ack_frame.payload).expect("decode task.cancelled_ack");
    assert_eq!(
        ack,
        TaskCancelledAckPayload {
            task_id: TaskId::new(TASK_A).unwrap(),
            recorded: true,
        }
    );

    let bye = session::envelope(
        &worker_id,
        WorkerWireKind::WorkerBye,
        None,
        WorkerByePayload {
            reason: Some("test complete".to_owned()),
        },
    );
    wss::send_and_close(sink, &bye, Duration::from_secs(1))
        .await
        .expect("send worker.bye");

    let (hello_frame, observed_cancelled) = server.await.expect("join mock Hub");
    assert!(hello_frame.message_id.starts_with("msg_"));
    let observed_hello: WorkerHelloPayload =
        serde_json::from_value(hello_frame.payload).expect("decode worker.hello");
    assert_eq!(observed_hello, hello);
    assert_eq!(
        observed_hello.retained_task_ids,
        vec![TaskId::new(TASK_A).unwrap(), TaskId::new(TASK_B).unwrap(),]
    );
    assert_eq!(observed_cancelled, cancelled);
}

#[tokio::test]
async fn registration_times_out_without_welcome_under_the_lease_bound() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let (hello_seen_tx, hello_seen_rx) = oneshot::channel();
    let server = tokio::spawn(async move {
        let mut socket = accept_authorized(&listener).await;
        let hello = read_envelope(&mut socket).await;
        assert_eq!(hello.kind, WorkerWireKind::WorkerHello);
        hello_seen_tx.send(()).expect("report observed hello");
        std::future::pending::<()>().await;
    });

    let tls = build_tls_config(None).unwrap();
    let worker = credentials();
    let client = tokio::spawn(async move {
        session::connect_and_register(&format!("http://{address}"), &worker, &tls, hello_payload())
            .await
    });
    hello_seen_rx.await.expect("Worker sent hello");

    tokio::time::pause();
    let error = match client.await.expect("join registration") {
        Err(error) => error,
        Ok(_) => panic!("a silent Hub must not register the Worker"),
    };
    assert!(matches!(&error, HandshakeError::TimedOut), "{error:?}");
    assert!(!error.is_fatal(), "a missing welcome is retryable");

    server.abort();
    assert!(
        server
            .await
            .expect_err("mock Hub was aborted")
            .is_cancelled(),
        "mock Hub task stopped after timeout"
    );
}

#[tokio::test]
async fn registration_reports_a_hub_close_before_welcome() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut socket = accept_authorized(&listener).await;
        let hello = read_envelope(&mut socket).await;
        assert_eq!(hello.kind, WorkerWireKind::WorkerHello);
        socket.close(None).await.expect("close before welcome");
    });

    let tls = build_tls_config(None).unwrap();
    let error = match session::connect_and_register(
        &format!("http://{address}"),
        &credentials(),
        &tls,
        hello_payload(),
    )
    .await
    {
        Err(error) => error,
        Ok(_) => panic!("a hub close before welcome must not register the Worker"),
    };
    assert!(matches!(&error, HandshakeError::Closed), "{error:?}");
    assert!(!error.is_fatal(), "a closed handshake is retryable");
    server.await.expect("join mock Hub");
}

#[tokio::test]
async fn periodic_heartbeats_keep_running_until_serial_work_finishes() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut socket = accept_authorized(&listener).await;
        let mut heartbeats = Vec::new();
        loop {
            let frame = read_envelope(&mut socket).await;
            match frame.kind {
                WorkerWireKind::WorkerHeartbeat => {
                    let payload: WorkerHeartbeatPayload =
                        serde_json::from_value(frame.payload).expect("decode heartbeat");
                    heartbeats.push(payload);
                }
                WorkerWireKind::WorkerBye => break heartbeats,
                other => panic!("unexpected Worker frame: {other:?}"),
            }
        }
    });

    let tls = build_tls_config(None).unwrap();
    let socket = wss::connect(&format!("http://{address}"), CREDENTIAL, &tls)
        .await
        .expect("connect loopback Worker socket");
    let (mut sink, _source) = socket.split();
    let worker_id = credentials().worker_id;
    let expected = WorkerHeartbeatPayload {
        live_task_ids: vec![TaskId::new(TASK_A).unwrap()],
        ..Default::default()
    };
    let heartbeat = expected.clone();
    let work = async {
        tokio::time::sleep(Duration::from_secs(16)).await;
        "handoff-complete"
    };

    tokio::time::pause();
    let mut ticker = interval_at(
        Instant::now() + Duration::from_secs(5),
        Duration::from_secs(5),
    );
    let result = session::heartbeat_while(
        &mut ticker,
        &mut sink,
        &worker_id,
        move || heartbeat.clone(),
        work,
    )
    .await
    .expect("complete serial work while heartbeating");
    assert_eq!(result, "handoff-complete");

    let bye = session::envelope(
        &worker_id,
        WorkerWireKind::WorkerBye,
        None,
        WorkerByePayload { reason: None },
    );
    wss::send_and_close(sink, &bye, Duration::from_secs(1))
        .await
        .expect("send worker.bye");

    assert_eq!(
        server.await.expect("join mock Hub"),
        vec![expected.clone(), expected.clone(), expected]
    );
}

#[tokio::test]
async fn oversized_outgoing_frame_is_rejected_before_wire_write() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut socket = accept_authorized(&listener).await;
        read_envelope(&mut socket).await.kind
    });

    let tls = build_tls_config(None).unwrap();
    let socket = wss::connect(&format!("http://{address}"), CREDENTIAL, &tls)
        .await
        .expect("connect loopback Worker socket");
    let (mut sink, _source) = socket.split();
    let worker_id = credentials().worker_id;
    let oversized = frame(
        WorkerWireKind::WorkerHeartbeat,
        worker_id.clone(),
        Value::String("x".repeat(MAX_WS_FRAME_BYTES)),
    );
    let encoded_len = serde_json::to_string(&oversized).unwrap().len();
    assert!(encoded_len > MAX_WS_FRAME_BYTES);

    let error = wss::send(&mut sink, &oversized)
        .await
        .expect_err("an oversized outgoing frame must fail before writing");
    assert!(
        matches!(error, WssError::FrameTooLarge(size) if size == encoded_len),
        "unexpected error: {error}"
    );

    let bye = session::envelope(
        &worker_id,
        WorkerWireKind::WorkerBye,
        None,
        WorkerByePayload { reason: None },
    );
    wss::send_and_close(sink, &bye, Duration::from_secs(1))
        .await
        .expect("send worker.bye");
    assert_eq!(
        server.await.expect("join mock Hub"),
        WorkerWireKind::WorkerBye,
        "the rejected oversized frame never reached the Hub"
    );
}

#[tokio::test]
async fn oversized_incoming_frame_is_rejected_by_the_transport() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let mut socket = accept_authorized(&listener).await;
        let oversized = Message::Text("x".repeat(MAX_WS_FRAME_BYTES + 1));
        let _ = socket.send(oversized).await;
    });

    let tls = build_tls_config(None).unwrap();
    let socket = wss::connect(&format!("http://{address}"), CREDENTIAL, &tls)
        .await
        .expect("connect loopback Worker socket");
    let (_sink, mut source) = socket.split();
    let error = wss::next(&mut source)
        .await
        .expect_err("an oversized incoming frame must fail");
    match error {
        WssError::Transport(message) => {
            assert!(
                message.contains("Message too long"),
                "unexpected transport error: {message}"
            );
        }
        other => panic!("expected a transport capacity failure, got {other:?}"),
    }
    server.await.expect("join mock Hub");
}
