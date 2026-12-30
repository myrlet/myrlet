#![allow(unused_imports)]

use crate::common::{self, *};

#[tokio::test]
async fn stream_only_invalidates_live_writes_and_snapshot_recovers_prior_state() {
    let hub = start().await;
    let prior = publish_task(&hub, "before-subscribe").await;
    let mut stream = open_events(&hub, ADMIN).await;
    let snapshot = hub.get_admin("/v1/snapshot").await.1;
    assert!(snapshot.get("eventCursor").is_none());
    assert_eq!(snapshot["tasks"][0]["id"], prior);
    let live = publish_task(&hub, "after-subscribe").await;
    let first = stream.next(DELIVERY_BOUND).await.unwrap().unwrap();
    assert_eq!(first["payload"]["taskId"], live);
    assert!(first.get("seq").is_none());
}

/// A live SSE subscriber that falls a full broadcast backlog behind disconnects at the HTTP
/// boundary instead of receiving replayed history. A resumable reader must use a cursor to
/// recover missed events from the larger replay ring.
#[tokio::test]
async fn a_lagging_live_stream_disconnects_without_replaying_history() {
    use tower::ServiceExt;

    let hub = start().await;
    let request = axum::http::Request::builder()
        .method("GET")
        .uri("/v1/events")
        .header("authorization", format!("Bearer {ADMIN}"))
        .header("accept", "text/event-stream")
        .body(axum::body::Body::empty())
        .unwrap();
    let response = hub::build_router(hub.state().clone())
        .oneshot(request)
        .await
        .expect("the SSE route responds");
    assert_eq!(response.status().as_u16(), 200);
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    assert!(
        content_type.starts_with("text/event-stream"),
        "unexpected content type: {content_type}"
    );

    // The handler subscribed before returning the response, but the test deliberately does
    // not poll the body while the bounded broadcast backlog overflows.
    let body = response.into_body();
    for index in 0..=hub::LIVE_CAPACITY {
        hub.state().publish_event(Some(json_event(index)));
    }
    let bytes = axum::body::to_bytes(body, 64 * 1024)
        .await
        .expect("the lagging stream ends cleanly");
    assert!(
        bytes.is_empty(),
        "a lagging live stream must disconnect without replaying {} bytes of history",
        bytes.len()
    );
}

/// Presence is a live Hub fact: connecting, losing the socket, and reconnecting each publish
/// one invalidation, so an idle Web view never keeps a stale online/offline state.
#[tokio::test]
async fn worker_presence_is_invalidated_on_connect_disconnect_and_reconnect() {
    let hub = start().await;
    let mut stream = open_events(&hub, ADMIN).await;
    let (worker_id, credential) = hub.pair().await;

    let (socket, _connection) = hub.connect(&worker_id, &credential).await;
    assert!(
        next_presence(&mut stream, &worker_id, DELIVERY_BOUND).await,
        "installation publishes an online hint"
    );

    drop(socket);
    assert!(
        !next_presence(&mut stream, &worker_id, DELIVERY_BOUND).await,
        "the removed connection publishes an offline hint"
    );

    // The same-inventory reconnect publishes one online hint and no stale offline one.
    let (_socket, _connection) = hub.connect(&worker_id, &credential).await;
    assert!(
        next_presence(&mut stream, &worker_id, DELIVERY_BOUND).await,
        "reconnecting publishes an online hint"
    );
}

/// The next presence frame for `worker_id`, decoded as its online flag.
async fn next_presence(stream: &mut SseStream, worker_id: &str, bound: Duration) -> bool {
    loop {
        let event = stream
            .next(bound)
            .await
            .expect("a presence invalidation")
            .expect("the stream stays open");
        if event["kind"] == "worker.presence" && event["payload"]["workerId"] == worker_id {
            return event["payload"]["online"]
                .as_bool()
                .expect("the presence payload carries online");
        }
    }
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
    let (worker_id, credential, mut stream) = owner_stream(&hub).await;

    let path = format!("/v1/workers/{worker_id}/revoke");
    assert_eq!(hub.post_admin(&path, None, None).await.0, 204);
    let marker = publish_task(&hub, "after-revocation").await;

    assert_revoked_before(&mut stream, &marker).await;
    let refused = tokio::time::timeout(
        Duration::from_secs(2),
        hub.get_as("/v1/events", &credential),
    )
    .await
    .expect("a revoked Worker stream must be rejected instead of opening");
    assert_eq!(refused.0, 401, "{}", refused.1);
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
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;
    hub.set_tier(&worker_id, "worker").await;
    let denied = hub.get_as("/v1/events", &credential).await;
    assert_eq!(denied.0, 403, "{}", denied.1);

    // Re-promoted, it opens a stream that the next demotion still ends.
    hub.set_tier(&worker_id, "owner").await;
    let mut stream = open_events(&hub, &credential).await;
    hub.set_tier(&worker_id, "worker").await;
    let marker = publish_task(&hub, "after-second-demotion").await;
    assert_revoked_before(&mut stream, &marker).await;
}

#[tokio::test]
async fn an_admin_stream_keeps_receiving_events() {
    let hub = start().await;
    let mut stream = open_events(&hub, common::ADMIN).await;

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
    hub.approve(&demoted).await;
    hub.set_tier(&demoted, "owner").await;
    let mut demoted_stream = open_events(&hub, &demoted_credential).await;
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
    let denied = hub.get_as("/v1/events", &credential).await;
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

/// An owner-tier Worker with a live global stream proven by one delivered event.
///
async fn owner_stream(hub: &common::Hub) -> (String, String, SseStream) {
    let (worker_id, credential) = hub.pair().await;
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;
    let mut stream = open_events(hub, &credential).await;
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
async fn an_unaffected_stream_keeps_receiving_while_another_is_revoked() {
    let hub = start().await;
    let (revoked_id, revoked_token) = {
        let (reply, _) = hub
            .store()
            .run_local_admin(
                protocol::LocalAdminCommand::CredentialIssue {
                    tier: protocol::ApiCredentialTier::Admin,
                    label: None,
                },
                protocol::now_ms(),
            )
            .await
            .unwrap();
        let issued = reply.admin_credential.expect("issued credential");
        (issued.credential_id, issued.credential)
    };
    let mut revoked_stream = open_events(&hub, &revoked_token).await;
    let mut other_stream = open_events(&hub, common::ADMIN).await;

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

/// Open `/v1/events` with an explicit query string and assert authorization succeeded.
async fn open_events_query(hub: &Hub, token: &str, query: &str) -> SseStream {
    let response = reqwest::Client::new()
        .get(format!("{}/v1/events?{query}", hub.base))
        .bearer_auth(token)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .unwrap();
    assert_eq!(
        response.status().as_u16(),
        200,
        "SSE open rejected: {:?}",
        response.text().await
    );
    SseStream::from_response(response)
}

#[tokio::test]
async fn stream_events_carry_monotonic_event_seq_and_one_epoch() {
    let hub = start().await;
    let mut stream = open_events(&hub, ADMIN).await;

    let first_task = publish_task(&hub, "positioned-a").await;
    let first = wait_for_task(&mut stream, &first_task, DELIVERY_BOUND).await;
    let first_queued = wait_for_task(&mut stream, &first_task, DELIVERY_BOUND).await;
    let second_task = publish_task(&hub, "positioned-b").await;
    let second = wait_for_task(&mut stream, &second_task, DELIVERY_BOUND).await;

    let first_seq = first["eventSeq"].as_u64().expect("eventSeq is a number");
    let created_queued_seq = first_queued["eventSeq"]
        .as_u64()
        .expect("eventSeq is a number");
    let second_seq = second["eventSeq"].as_u64().expect("eventSeq is a number");
    assert!(first_seq >= 1, "eventSeq starts at one: {first_seq}");
    assert_eq!(created_queued_seq, first_seq + 1);
    assert_eq!(second_seq, created_queued_seq + 1);
    let epoch = first["epochId"].as_str().expect("epochId is a string");
    assert!(!epoch.is_empty());
    assert_eq!(first_queued["epochId"], epoch);
    assert_eq!(second["epochId"], epoch);
}

#[tokio::test]
async fn after_event_replays_missed_events_in_order_without_duplicates() {
    let hub = start().await;
    let mut live = open_events(&hub, ADMIN).await;
    let before = publish_task(&hub, "before-gap").await;
    let _created = wait_for_task(&mut live, &before, DELIVERY_BOUND).await;
    let observed = wait_for_task(&mut live, &before, DELIVERY_BOUND).await;
    let cursor = observed["eventSeq"].as_u64().expect("eventSeq");
    let epoch = observed["epochId"].as_str().expect("epochId").to_owned();
    drop(live);

    let missed = publish_task(&hub, "during-gap").await;
    let query = format!("after_event={cursor}&epoch={epoch}");
    let mut resumed = open_events_query(&hub, ADMIN, &query).await;
    let first = resumed
        .next(DELIVERY_BOUND)
        .await
        .expect("replayed event")
        .expect("stream stays open");
    let second = resumed
        .next(DELIVERY_BOUND)
        .await
        .expect("second replayed event")
        .expect("stream stays open");
    assert_eq!(first["eventSeq"], cursor + 1);
    assert_eq!(second["eventSeq"], cursor + 2);
    assert_eq!(first["payload"]["taskId"], missed.as_str());
    assert_eq!(second["payload"]["taskId"], missed.as_str());
    assert_eq!(first["epochId"], epoch.as_str());

    let after = publish_task(&hub, "after-resume").await;
    let live_event = resumed
        .next(DELIVERY_BOUND)
        .await
        .expect("live event")
        .expect("stream stays open");
    assert_eq!(live_event["eventSeq"], cursor + 3);
    assert_eq!(live_event["payload"]["taskId"], after.as_str());
}

#[tokio::test]
async fn after_event_outside_the_replay_ring_emits_resync_required() {
    let hub = start().await;
    for index in 0..hub::REPLAY_CAPACITY + 5 {
        hub.state().publish_event(Some(json_event(index)));
    }
    let mut stream = open_events_query(&hub, ADMIN, "after_event=0").await;
    let resync = stream
        .next(DELIVERY_BOUND)
        .await
        .expect("resync hint")
        .expect("stream stays open");
    assert_eq!(resync["kind"], "resyncRequired");
    assert_eq!(resync["payload"]["reason"], "evicted");
    assert_eq!(resync["payload"]["resyncRequired"], true);
    assert_eq!(
        resync["eventSeq"],
        u64::try_from(hub::REPLAY_CAPACITY + 5).unwrap()
    );
    assert_eq!(resync["payload"]["earliestRetainedEventSeq"], 6);
}

fn json_event(index: usize) -> protocol::HubEventEnvelope {
    protocol::HubEventEnvelope {
        kind: "task.updated".into(),
        created_at_ms: i64::try_from(index).unwrap(),
        payload: serde_json::json!({}),
    }
}

#[tokio::test]
async fn a_new_hub_epoch_emits_resync_required_for_an_old_cursor() {
    let first_hub = start().await;
    let mut stream = open_events(&first_hub, ADMIN).await;
    let task = publish_task(&first_hub, "epoch-one").await;
    let observed = wait_for_task(&mut stream, &task, DELIVERY_BOUND).await;
    let cursor = observed["eventSeq"].as_u64().expect("eventSeq");
    let old_epoch = observed["epochId"].as_str().expect("epochId").to_owned();
    drop(stream);

    let second_hub = start().await;
    let mut resumed = open_events_query(
        &second_hub,
        ADMIN,
        &format!("after_event={cursor}&epoch={old_epoch}"),
    )
    .await;
    let resync = resumed
        .next(DELIVERY_BOUND)
        .await
        .expect("resync hint")
        .expect("stream stays open");
    assert_eq!(resync["kind"], "resyncRequired");
    assert_eq!(resync["payload"]["reason"], "epochMismatch");
    assert_eq!(resync["payload"]["requestedEpoch"], old_epoch.as_str());
    assert_eq!(resync["payload"]["requestedAfterEvent"], cursor);
    let new_epoch = resync["epochId"].as_str().expect("new epochId");
    assert_ne!(new_epoch, old_epoch);
}

#[tokio::test]
async fn event_resume_query_is_validated() {
    let hub = start().await;
    for (query, param) in [
        ("after_event=abc", "after_event"),
        ("after_event=1&after_event=2", "after_event"),
        ("epoch=only-an-epoch", "epoch"),
        ("after_event=1&epoch=", "epoch"),
    ] {
        let (status, body) = hub.get_admin(&format!("/v1/events?{query}")).await;
        assert_eq!(status, 400, "{query}: {body}");
        assert_eq!(body["error"], "InvalidInput", "{query}: {body}");
        assert_eq!(body["param"], param, "{query}: {body}");
    }
    for path in ["/v1/events", "/v1/events?after_event=1"] {
        let response = reqwest::Client::new()
            .get(format!("{}{path}", hub.base))
            .bearer_auth(ADMIN)
            .header("last-event-id", "1")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status().as_u16(), 400, "{path}");
        let body: Value = response.json().await.unwrap();
        assert_eq!(body["error"], "InvalidInput", "{path}: {body}");
        assert_eq!(body["param"], "Last-Event-ID", "{path}: {body}");
        assert!(
            body["hint"]
                .as_str()
                .is_some_and(|hint| hint.contains("after_event")),
            "{path}: {body}"
        );
    }
}

mod replay;
