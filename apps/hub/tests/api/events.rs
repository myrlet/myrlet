#![allow(unused_imports)]

use crate::common::{self, *};

#[tokio::test]
async fn event_stream_backfills_and_streams_live() {
    let hub = start().await;
    let definition = json!({ "title": "t", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("sse-1"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    let mut stream = common::open_events(&hub, ADMIN, None).await;
    let backfilled = stream.next(Duration::from_secs(5)).await.unwrap();
    let backfilled = backfilled.expect("a backfilled frame");
    assert_eq!(backfilled["kind"], "task.created");

    let live = hub.post_admin("/v1/tasks", Some("sse-2"), Some(&definition));
    assert_eq!(live.await.0, 201);
    let live = stream.next(Duration::from_secs(5)).await.unwrap();
    let live = live.expect("a live frame");
    assert!(live["seq"].as_u64().unwrap() > backfilled["seq"].as_u64().unwrap());
}

#[tokio::test]
async fn demoting_an_owner_terminates_its_global_stream() {
    let hub = start().await;
    let (worker_id, _credential, mut stream) = owner_stream(&hub).await;

    hub.set_tier(&worker_id, "worker").await;
    // Commit an event the demoted credential must never see.
    let marker = publish_task(&hub, "after-demotion").await;

    assert_revoked_before(&mut stream, &marker).await;
}

#[tokio::test]
async fn revoking_a_worker_terminates_its_global_stream() {
    let hub = start().await;
    let (worker_id, _credential, mut stream) = owner_stream(&hub).await;

    let path = format!("/v1/workers/{worker_id}/revoke");
    assert_eq!(hub.post_admin(&path, None, None).await.0, 204);
    let marker = publish_task(&hub, "after-revocation").await;

    assert_revoked_before(&mut stream, &marker).await;
}

#[tokio::test]
async fn rotating_a_worker_terminates_its_global_stream() {
    let hub = start().await;
    let (worker_id, _credential, mut stream) = owner_stream(&hub).await;

    let path = format!("/v1/workers/{worker_id}/rotate");
    let rotated = hub.post_admin(&path, None, None).await;
    assert_eq!(rotated.0, 200, "rotation failed: {rotated:?}");
    let marker = publish_task(&hub, "after-rotation").await;

    // The stream opened with the previous credential, which rotation fenced.
    assert_revoked_before(&mut stream, &marker).await;
}

#[tokio::test]
async fn an_owner_opened_after_an_earlier_demotion_runs_until_it_is_demoted() {
    let hub = start().await;
    // A Worker that already had (and lost) owner authority can never open a global stream.
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;
    hub.set_tier(&worker_id, "worker").await;
    let denied = hub
        .request("GET", "/v1/events", Some(&credential), None, None)
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);

    // Re-promoted, it opens a stream that the next demotion still ends.
    hub.set_tier(&worker_id, "owner").await;
    let cursor = hub.store().latest_seq().await.unwrap();
    let mut stream = open_events(&hub, &credential, Some(cursor)).await;
    hub.set_tier(&worker_id, "worker").await;
    let marker = publish_task(&hub, "after-second-demotion").await;
    assert_revoked_before(&mut stream, &marker).await;
}

#[tokio::test]
async fn an_admin_stream_keeps_receiving_events() {
    let hub = start().await;
    let mut stream = open_events(&hub, common::ADMIN, None).await;

    for key in ["admin-1", "admin-2"] {
        let task_id = publish_task(&hub, key).await;
        wait_for_task(&mut stream, &task_id, DELIVERY_BOUND).await;
    }
}

#[tokio::test]
async fn another_workers_owner_stream_is_unaffected() {
    let hub = start().await;
    // A separate Worker that will be demoted, so neither Owner's own identity changes.
    let (demoted, demoted_credential) = hub.pair().await;
    hub.set_tier(&demoted, "owner").await;
    let cursor = hub.store().latest_seq().await.unwrap();
    let mut demoted_stream = open_events(&hub, &demoted_credential, Some(cursor)).await;
    let (_owner, _owner_credential, mut owner_stream) = owner_stream(&hub).await;

    // Demote the third Worker; the independent owner's stream must keep delivering.
    hub.set_tier(&demoted, "worker").await;
    let marker = publish_task(&hub, "after-third-demotion").await;
    wait_for_task(&mut owner_stream, &marker, DELIVERY_BOUND).await;

    // The demoted stream ends without receiving that event.
    assert_revoked_before(&mut demoted_stream, &marker).await;
}

#[tokio::test]
async fn a_worker_tier_credential_cannot_open_a_global_stream() {
    let hub = start().await;
    let (_, credential) = hub.pair().await;
    // A new pairing is `worker` tier: global event reads are forbidden.
    let denied = hub
        .request("GET", "/v1/events", Some(&credential), None, None)
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    assert_eq!(denied.1["requiredTier"], "owner");
    assert_eq!(denied.1["currentTier"], "worker");
}

#[tokio::test]
async fn revoking_a_live_owner_does_not_leak_a_pre_marked_event() {
    let hub = start().await;
    let (worker_id, _credential, mut stream) = owner_stream(&hub).await;

    // Publish, then revoke and publish again without draining. The stream must end with
    // the first event unread; the second must never appear.
    publish_task(&hub, "before-revoke").await;
    let path = format!("/v1/workers/{worker_id}/revoke");
    assert_eq!(hub.post_admin(&path, None, None).await.0, 204);
    let after = publish_task(&hub, "after-revoke").await;

    let frames = collect_until_end(&mut stream, REVOCATION_BOUND).await;
    assert!(
        !frames
            .iter()
            .any(|event| event["payload"]["taskId"] == after),
        "no event created after revocation may be delivered"
    );
}

#[tokio::test]
async fn the_reader_preserves_frames_across_chunks_and_never_drops_buffered_data() {
    // Two frames in one transport chunk must be returned one at a time, and a frame split
    // across chunks must be completed rather than discarded or merged.
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = server.accept().await.unwrap();
        read_request_head(&mut socket).await;
        use tokio::io::AsyncWriteExt;
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nTransfer-Encoding: chunked\r\n\r\n",
            )
            .await
            .unwrap();
        // First chunk: two full frames plus the first half of a third. Each event is one
        // `data:` line followed by the blank line that terminates it.
        let first = "data: {\"seq\":1}\n\ndata: {\"seq\":2}\n\ndata: {\"se";
        write_chunk(&mut socket, first.as_bytes()).await;
        // Second chunk: the rest of frame three, then end of stream.
        write_chunk(&mut socket, b"q\":3}\n\n").await;
        socket.write_all(b"0\r\n\r\n").await.unwrap();
    });

    let response = reqwest::Client::new()
        .get(format!("http://{address}/stream"))
        .send()
        .await
        .unwrap();
    let mut stream = common::SseStream::from_response(response);
    let mut seqs = Vec::new();
    loop {
        match stream.next(Duration::from_secs(2)).await {
            Ok(Some(event)) => seqs.push(event["seq"].as_u64().unwrap()),
            Ok(None) | Err(SseOutcome::Ended) => break,
            Err(outcome) => panic!("the stream must end with EOF, not {outcome:?}"),
        }
    }
    assert_eq!(seqs, vec![1, 2, 3]);
}

#[tokio::test]
async fn a_response_body_that_ends_early_is_a_transport_error_not_an_end() {
    // A complete frame delivered before the body is truncated must still be returned, and
    // the truncation itself must surface as a transport error. Treating it as a normal EOF
    // would let an interrupted or reset stream pass for a clean server-side end.
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = server.local_addr().unwrap();
    tokio::spawn(async move {
        let (mut socket, _) = server.accept().await.unwrap();
        read_request_head(&mut socket).await;
        use tokio::io::AsyncWriteExt;
        socket
            .write_all(
                b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: 100\r\n\r\n",
            )
            .await
            .unwrap();
        // One complete frame plus the first half of the next, then a clean close that is
        // still short of the declared length.
        socket
            .write_all(b"data: {\"seq\":1}\n\ndata: {\"se")
            .await
            .unwrap();
        socket.shutdown().await.unwrap();
    });

    let response = reqwest::Client::new()
        .get(format!("http://{address}/stream"))
        .send()
        .await
        .unwrap();
    let mut stream = common::SseStream::from_response(response);
    let first = stream.next(Duration::from_secs(2)).await.unwrap().unwrap();
    assert_eq!(
        first["seq"], 1,
        "a complete frame before the truncation survives"
    );
    match stream.next(Duration::from_secs(2)).await {
        Err(SseOutcome::TransportError(message)) => {
            assert!(!message.is_empty(), "the transport error carries its cause");
        }
        other => panic!("a truncated body must be a transport error, not {other:?}"),
    }
}

/// Read and discard one HTTP request head before the mock server responds.
///
/// A mock that closes with request bytes still unread makes the kernel reset the connection
/// instead of ending it, so the client correctly reports a transport error rather than EOF.
/// Draining the request first keeps the mock's close a clean end of stream.
async fn read_request_head(socket: &mut tokio::net::TcpStream) {
    use tokio::io::AsyncReadExt;
    let mut request = Vec::new();
    let mut chunk = [0u8; 1024];
    while !request.ends_with(b"\r\n\r\n") {
        match socket.read(&mut chunk).await {
            Ok(0) | Err(_) => return,
            Ok(read) => request.extend_from_slice(&chunk[..read]),
        }
    }
}

/// How long a demoted/revoked stream may keep delivering before it must end.
const REVOCATION_BOUND: Duration = Duration::from_secs(5);

/// How long to wait for a committed event that the stream must still deliver.
const DELIVERY_BOUND: Duration = Duration::from_secs(5);

/// Submit one Task as Admin, producing a global `task.created`/`task.queued` pair.
async fn publish_task(hub: &common::Hub, key: &str) -> String {
    let definition = json!({ "title": key, "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some(key), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    created.1["task"]["id"].as_str().unwrap().to_owned()
}

/// Read frames until one names `task_id`, failing on end or timeout.
async fn wait_for_task(stream: &mut SseStream, task_id: &str, timeout: Duration) -> Value {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match stream.next(remaining).await {
            Ok(Some(event)) if event["payload"]["taskId"] == task_id => return event,
            Ok(Some(_)) => continue,
            Ok(None) => panic!("stream ended before an event for {task_id}"),
            Err(outcome) => panic!("{outcome:?} before an event for {task_id}"),
        }
    }
}

/// An owner-tier Worker with a live global stream proven by one delivered event.
///
/// The stream resumes at the newest committed event so a later authorization change cannot
/// make it replay history; only events created after this point can be guarded.
async fn owner_stream(hub: &common::Hub) -> (String, String, SseStream) {
    let (worker_id, credential) = hub.pair().await;
    hub.set_tier(&worker_id, "owner").await;
    let cursor = hub.store().latest_seq().await.unwrap();
    let mut stream = open_events(hub, &credential, Some(cursor)).await;
    let task_id = publish_task(hub, "stream-open").await;
    wait_for_task(&mut stream, &task_id, DELIVERY_BOUND).await;
    (worker_id, credential, stream)
}

/// Assert the stream terminates with EOF and never delivers a Task event created after it
/// started draining, then confirm no further frame is delivered.
async fn assert_revoked_before(stream: &mut SseStream, revoke_marker: &str) {
    let frames = collect_until_end(stream, REVOCATION_BOUND).await;
    let leaked: Vec<&Value> = frames
        .iter()
        .filter(|event| event["payload"]["taskId"] == *revoke_marker)
        .collect();
    assert!(
        leaked.is_empty(),
        "a revoked stream must not deliver an event created after authorization loss: {leaked:?}"
    );
    // A terminated stream never resumes, and it is still a normal EOF, not a new error.
    match stream.next(Duration::from_millis(200)).await {
        Err(SseOutcome::Ended) => {}
        other => panic!("a terminated stream stays ended, not {other:?}"),
    }
}

async fn write_chunk(socket: &mut tokio::net::TcpStream, body: &[u8]) {
    use tokio::io::AsyncWriteExt;
    socket
        .write_all(format!("{:x}\r\n", body.len()).as_bytes())
        .await
        .unwrap();
    socket.write_all(body).await.unwrap();
    socket.write_all(b"\r\n").await.unwrap();
}

#[tokio::test]
async fn a_row_committed_during_partial_replay_reaches_a_live_stream() {
    let hub = start().await;
    // A batch already waiting to be replayed.
    for index in 0..5 {
        publish_task(&hub, &format!("seed-{index}")).await;
    }
    let cursor = 0;
    let mut stream = open_events(&hub, common::ADMIN, Some(cursor)).await;
    // Read one backfilled frame, leaving the batch partially delivered.
    let first = stream.next(Duration::from_secs(5)).await;
    assert!(
        matches!(first, Ok(Some(_))),
        "the first backfill frame: {first:?}"
    );

    // Commit a new row; the stream must deliver it from its next wakeup, not stall.
    let late = publish_task(&hub, "late").await;
    wait_for_task(&mut stream, &late, DELIVERY_BOUND).await;
}

#[tokio::test]
async fn an_unaffected_stream_keeps_receiving_while_another_is_revoked() {
    let hub = start().await;
    let (revoked_id, revoked_token) = {
        let issued = hub
            .request("POST", "/v1/auth/device-requests", None, None, None)
            .await;
        assert_eq!(issued.0, 201, "{}", issued.1);
        let request_id = issued.1["requestId"].as_str().unwrap().to_string();
        hub.store()
            .run_local_admin(
                myrlet_protocol::LocalAdminCommand::DeviceRequestApprove { request_id },
                myrlet_hub::state::now_ms(),
            )
            .await
            .unwrap();
        let polled = reqwest::Client::new()
            .post(format!("{}/v1/auth/device-token", hub.base))
            .header(
                "Authorization",
                format!("Device {}", issued.1["deviceCode"].as_str().unwrap()),
            )
            .send()
            .await
            .unwrap();
        let body: Value = polled.json().await.unwrap();
        (
            body["credentialId"].as_str().unwrap().to_string(),
            body["credential"].as_str().unwrap().to_string(),
        )
    };
    let cursor = hub.store().latest_seq().await.unwrap();
    let mut revoked_stream = open_events(&hub, &revoked_token, Some(cursor)).await;
    let mut other_stream = open_events(&hub, common::ADMIN, Some(cursor)).await;

    let revoked = hub
        .delete_admin(&format!("/v1/admin/credentials/{revoked_id}"))
        .await;
    assert_eq!(revoked.0, 204, "{}", revoked.1);

    // The unaffected Admin stream still delivers; the revoked one does not.
    let marker = publish_task(&hub, "after-revoke").await;
    wait_for_task(&mut other_stream, &marker, DELIVERY_BOUND).await;
    let frames = collect_until_end(&mut revoked_stream, REVOCATION_BOUND).await;
    assert!(
        !frames
            .iter()
            .any(|event| event["payload"]["taskId"] == marker),
        "a revoked stream must not receive a later frame"
    );
}
