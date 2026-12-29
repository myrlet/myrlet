//! Connection-fence and header-bound tests for the Hub HTTP ingress.

use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use protocol::{MyrletHome, WorkerId};
use tokio::sync::{mpsc, oneshot};

use super::*;
use crate::config::HubConfig;
use crate::state::{HubState, LiveWorker};

fn state() -> HubState {
    let home = tempfile::tempdir().unwrap();
    let config = HubConfig {
        bind_addr: "127.0.0.1:0".parse().unwrap(),
        home: MyrletHome::resolve(Some(home.path())).unwrap(),
        shutdown_timeout_ms: 1_000,
        ui_enabled: false,
        archive_retention_days: None,
        webhooks: Vec::new(),
        mcp: Default::default(),
    };
    HubState::new(config, Arc::new(store::HubStore::open_in_memory().unwrap()))
}

fn live(connection_id: &str) -> LiveWorker {
    let (tx, _rx) = mpsc::channel(1);
    LiveWorker {
        connection_id: connection_id.to_owned(),
        tx,
    }
}

async fn mcp_admin() -> (HubState, HeaderMap, String) {
    let mut state = state();
    state.config.mcp.enabled = true;
    state.config.mcp.allow_admin_token = true;
    let (admin, _) = state
        .store
        .issue_admin_credential(protocol::now_ms())
        .await
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        format!("Bearer {}", admin.credential).parse().unwrap(),
    );
    (state, headers, admin.credential_id)
}

async fn mcp_worker() -> (HubState, HeaderMap, WorkerId) {
    let mut state = state();
    state.config.mcp.enabled = true;
    state.config.mcp.mode = protocol::McpMode::LightActions;
    let issued = state
        .store
        .create_enrollment_code(Some(600), None, false, protocol::now_ms())
        .await
        .unwrap();
    let request = serde_json::from_value(serde_json::json!({
        "enrollmentCode": issued.enrollment_code,
        "workerId": "000000000000000A",
    }))
    .unwrap();
    let (paired, _) = state
        .store
        .redeem_pairing_code(request, protocol::now_ms())
        .await
        .unwrap();
    let mut headers = HeaderMap::new();
    headers.insert(
        "authorization",
        format!("Bearer {}", paired.credential).parse().unwrap(),
    );
    (state, headers, paired.worker_id)
}

fn bearer_headers(token: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert("authorization", format!("Bearer {token}").parse().unwrap());
    headers
}

async fn command_state() -> (HubState, HeaderMap, HeaderMap) {
    let (state, admin, _) = mcp_admin().await;
    let enrollment = state
        .store
        .create_enrollment_code(None, None, true, protocol::now_ms())
        .await
        .unwrap();
    let (worker, _) = state
        .store
        .redeem_pairing_code(
            protocol::PairWorkerRequest {
                enrollment_code: enrollment.enrollment_code,
                worker_id: None,
            },
            protocol::now_ms(),
        )
        .await
        .unwrap();
    (state, admin, bearer_headers(&worker.credential))
}

fn get_request(path: &str, headers: &HeaderMap) -> axum::http::Request<Body> {
    let mut request = axum::http::Request::builder().method("GET").uri(path);
    for (name, value) in headers {
        request = request.header(name, value);
    }
    request.body(Body::empty()).unwrap()
}

#[tokio::test]
async fn ordinary_get_commands_share_the_command_permit_pool() {
    use axum::http::StatusCode;
    use tower::ServiceExt;

    let (state, admin, worker) = command_state().await;
    let capacity = state.command_permits.available_permits();
    let _all = state
        .command_permits
        .try_acquire_many(capacity as u32)
        .unwrap();

    for (path, headers) in [
        ("/v1/spaces", &admin),
        ("/v1/roles", &admin),
        ("/v1/capabilities", &admin),
        ("/v1/webhooks", &admin),
        ("/v1/admin/credentials", &admin),
        ("/v1/worker/tasks/0000000000000001/result", &worker),
    ] {
        let response = build_router(state.clone())
            .oneshot(get_request(path, headers))
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            StatusCode::SERVICE_UNAVAILABLE,
            "{path} bypassed the shared command permit"
        );
    }

    let tasks = build_router(state.clone())
        .oneshot(get_request("/v1/tasks", &admin))
        .await
        .unwrap();
    assert_eq!(
        tasks.status(),
        StatusCode::OK,
        "large task reads must stay on the separate read permit pool"
    );

    let health = build_router(state.clone())
        .oneshot(get_request("/v1/health", &HeaderMap::new()))
        .await
        .unwrap();
    assert_eq!(health.status(), StatusCode::OK);

    let metadata = build_router(state.clone())
        .oneshot(get_request(
            "/.well-known/oauth-protected-resource",
            &HeaderMap::new(),
        ))
        .await
        .unwrap();
    assert_eq!(
        metadata.status(),
        StatusCode::NOT_FOUND,
        "unauthenticated OAuth metadata must not take a command permit"
    );

    let mut sse_headers = admin.clone();
    sse_headers.insert("accept", "text/event-stream".parse().unwrap());
    let events = build_router(state.clone())
        .oneshot(get_request("/v1/events", &sse_headers))
        .await
        .unwrap();
    assert_eq!(events.status(), StatusCode::OK);

    let connect = build_router(state.clone())
        .oneshot(get_request("/v1/worker/connect", &worker))
        .await
        .unwrap();
    assert_eq!(connect.status(), StatusCode::BAD_REQUEST);
    assert_ne!(
        connect.status(),
        StatusCode::SERVICE_UNAVAILABLE,
        "WSS admission must not take a command permit"
    );
}

#[tokio::test(start_paused = true)]
async fn direct_get_handlers_time_out_after_thirty_seconds() {
    use axum::http::StatusCode;
    use tower::ServiceExt;

    let (state, admin, worker) = command_state().await;
    let capacity = state.command_permits.available_permits();
    let _gate = state
        .response_test_gate
        .clone()
        .try_acquire_owned()
        .unwrap();

    for (path, headers) in [
        ("/v1/spaces", &admin),
        ("/v1/roles", &admin),
        ("/v1/capabilities", &admin),
        ("/v1/webhooks", &admin),
        ("/v1/admin/credentials", &admin),
        ("/v1/worker/tasks/0000000000000001/result", &worker),
    ] {
        let mut response =
            Box::pin(build_router(state.clone()).oneshot(get_request(path, headers)));
        assert!(futures::poll!(&mut response).is_pending());
        assert_eq!(state.command_permits.available_permits(), capacity - 1);

        tokio::time::advance(Duration::from_secs(30)).await;
        let response = response.await.unwrap();
        assert_eq!(
            response.status(),
            StatusCode::REQUEST_TIMEOUT,
            "{path} did not enforce the command timeout"
        );
        assert_eq!(state.command_permits.available_permits(), capacity);
    }
}

#[tokio::test]
async fn mcp_command_obeys_capacity_after_authentication_and_body_read() {
    use axum::extract::State;
    use axum::http::StatusCode;
    let (state, headers, _) = mcp_admin().await;
    let _all = state
        .command_permits
        .try_acquire_many(state.command_permits.available_permits() as u32)
        .unwrap();
    let unauthorized = mcp::post_mcp(State(state.clone()), HeaderMap::new(), Body::empty()).await;
    assert_eq!(unauthorized.status(), StatusCode::UNAUTHORIZED);

    let response = mcp::post_mcp(
        State(state.clone()),
        headers,
        Body::from(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#),
    )
    .await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn mcp_dispatch_obeys_command_capacity_after_body_admission() {
    use axum::extract::State;
    use axum::http::StatusCode;
    let (mut state, headers, _) = mcp_admin().await;
    state.command_permits = Arc::new(tokio::sync::Semaphore::new(1));
    let (held_tx, held_rx) = oneshot::channel::<tokio::sync::OwnedSemaphorePermit>();
    let stream_state = state.clone();
    let body = Body::from_stream(futures::stream::once(async move {
        let waiter_state = stream_state.clone();
        tokio::spawn(async move {
            let permit = waiter_state
                .command_permits
                .clone()
                .acquire_owned()
                .await
                .unwrap();
            let _ = held_tx.send(permit);
        });
        // Occupy the command permit while the body is still being read.
        tokio::task::yield_now().await;
        Ok::<_, std::io::Error>(r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#)
    }));

    let response = mcp::post_mcp(State(state.clone()), headers, body).await;
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let held = held_rx
        .await
        .expect("the queued waiter acquired the command permit");
    assert_eq!(state.command_permits.available_permits(), 0);
    drop(held);
    assert_eq!(state.command_permits.available_permits(), 1);
}

#[tokio::test(start_paused = true)]
async fn mcp_dispatch_times_out_after_thirty_seconds_under_paused_time() {
    use axum::extract::State;
    use axum::http::StatusCode;
    let (state, headers, worker_id) = mcp_worker().await;
    let fence = state.fence(&worker_id).await;
    let capacity = state.command_permits.available_permits();
    let body = serde_json::json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {"name": "myrlet_report_progress", "arguments": {}}
    })
    .to_string();
    let mut request = Box::pin(mcp::post_mcp(
        State(state.clone()),
        headers,
        Body::from(body),
    ));

    assert!(futures::poll!(&mut request).is_pending());
    assert_eq!(state.command_permits.available_permits(), capacity - 1);
    tokio::time::advance(Duration::from_secs(29)).await;
    assert!(futures::poll!(&mut request).is_pending());
    tokio::time::advance(Duration::from_secs(1)).await;
    let response = tokio::time::timeout(Duration::from_secs(1), request)
        .await
        .expect("MCP dispatch must honor the 30 s request timeout");
    assert_eq!(response.status(), StatusCode::REQUEST_TIMEOUT);
    drop(fence);
    assert_eq!(state.command_permits.available_permits(), capacity);
}

#[tokio::test]
async fn mcp_body_read_does_not_hold_a_command_permit() {
    let (state, headers, _) = mcp_admin().await;
    let capacity = state.command_permits.available_permits();
    let body = Body::from_stream(futures::stream::pending::<Result<String, std::io::Error>>());
    let mut request = Box::pin(mcp::post_mcp(
        axum::extract::State(state.clone()),
        headers,
        body,
    ));
    assert!(futures::poll!(&mut request).is_pending());
    assert_eq!(
        state.command_permits.available_permits(),
        capacity,
        "a slow body read must not occupy command capacity"
    );
    drop(request);
    assert_eq!(state.command_permits.available_permits(), capacity);
}

#[tokio::test]
async fn live_streams_share_one_pool_before_subscribing_and_release_on_drop() {
    use axum::extract::{Query, State};
    use axum::http::StatusCode;

    let (state, headers, _) = mcp_admin().await;
    let capacity = state.live_stream_permits.available_permits();
    let receivers = state.events.live_receiver_count();
    let held_all = state
        .live_stream_permits
        .try_acquire_many(capacity as u32)
        .unwrap();
    let query = || Query(vec![("after_event".to_owned(), "0".to_owned())]);

    let events_rejected = events::events(State(state.clone()), headers.clone(), query())
        .await
        .unwrap_err();
    assert_eq!(events_rejected.status(), StatusCode::SERVICE_UNAVAILABLE);
    let mcp_rejected = mcp::get_mcp(State(state.clone()), headers.clone()).await;
    assert_eq!(mcp_rejected.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        state.events.live_receiver_count(),
        receivers,
        "rejected streams must not subscribe or allocate replay state"
    );
    drop(held_all);

    let held_rest = state
        .live_stream_permits
        .try_acquire_many((capacity - 1) as u32)
        .unwrap();
    let events_response = events::events(State(state.clone()), headers.clone(), query())
        .await
        .unwrap();
    assert_eq!(events_response.status(), StatusCode::OK);
    assert_eq!(state.live_stream_permits.available_permits(), 0);
    assert_eq!(state.events.live_receiver_count(), receivers + 1);

    let mcp_rejected = mcp::get_mcp(State(state.clone()), headers.clone()).await;
    assert_eq!(mcp_rejected.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(state.events.live_receiver_count(), receivers + 1);

    drop(events_response);
    assert_eq!(state.live_stream_permits.available_permits(), 1);
    assert_eq!(state.events.live_receiver_count(), receivers);

    let mcp_response = mcp::get_mcp(State(state.clone()), headers).await;
    assert_eq!(mcp_response.status(), StatusCode::OK);
    assert_eq!(state.live_stream_permits.available_permits(), 0);
    assert_eq!(state.events.live_receiver_count(), receivers + 1);
    drop(mcp_response);
    assert_eq!(state.live_stream_permits.available_permits(), 1);
    assert_eq!(state.events.live_receiver_count(), receivers);
    drop(held_rest);
    assert_eq!(state.live_stream_permits.available_permits(), capacity);
}

#[tokio::test]
async fn mcp_rechecks_authority_and_shutdown_after_reading_the_body() {
    use axum::extract::State;
    use axum::http::StatusCode;
    for revoke in [true, false] {
        let (state, headers, credential) = mcp_admin().await;
        let during_read = state.clone();
        let body = Body::from_stream(futures::stream::once(async move {
            if revoke {
                during_read
                    .store
                    .revoke_admin_credential(credential, None, protocol::now_ms())
                    .await
                    .unwrap();
            } else {
                during_read.begin_shutdown();
            }
            Ok::<_, std::io::Error>(r#"{"jsonrpc":"2.0","method":"ping","id":1}"#)
        }));
        let response = mcp::post_mcp(State(state), headers, body).await;
        if revoke {
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
            assert!(response.headers().contains_key("www-authenticate"));
        } else {
            assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
        }
    }
}

const WATCH: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"myrlet_watch_attention","arguments":{"timeout_seconds":60}}}"#;

#[tokio::test]
async fn mcp_watch_does_not_hold_the_command_permit_while_waiting() {
    use axum::extract::State;
    let (state, headers, _) = mcp_admin().await;
    let _other = state
        .command_permits
        .try_acquire_many((state.command_permits.available_permits() - 1) as u32)
        .unwrap();
    let mut watch = Box::pin(mcp::post_mcp(
        State(state.clone()),
        headers.clone(),
        Body::from(WATCH),
    ));
    let waiting = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let pending = futures::poll!(&mut watch).is_pending();
            if pending && state.command_permits.available_permits() == 1 {
                return;
            }
            assert!(pending, "watch returned before entering its wait");
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(
        waiting.is_ok(),
        "watch kept the last command permit while waiting"
    );
    let ping = Body::from(r#"{"jsonrpc":"2.0","id":2,"method":"ping"}"#);
    let response = mcp::post_mcp(State(state.clone()), headers, ping).await;
    assert_ne!(
        response.status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE,
        "a waiting watch must leave a command permit for other commands"
    );
    drop(watch);
    assert_eq!(state.command_permits.available_permits(), 1);
}

#[tokio::test]
async fn mcp_batch_keeps_prior_receipts_but_stops_writes_after_shutdown_or_revocation() {
    use axum::extract::State;
    use serde_json::{json, Value};
    for revoke in [false, true] {
        let (mut state, headers, credential) = mcp_admin().await;
        state.config.mcp.mode = protocol::McpMode::Full;
        let capacity = state.command_permits.available_permits();
        let gate = state.space_message_idempotency_gate("admin", "first").await;
        let first = if revoke {
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "name":"myrlet_chat_post","arguments":{"space_id":"general","message":"hi","idempotency_key":"first"}
            }})
        } else {
            serde_json::from_str(WATCH).unwrap()
        };
        let batch = json!([first, {"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"myrlet_submit_task","arguments":{"title":"must not run","prompt":"no"}
        }}]);
        let mut request = Box::pin(mcp::post_mcp(
            State(state.clone()),
            headers,
            Body::from(batch.to_string()),
        ));
        assert!(futures::poll!(&mut request).is_pending());
        if revoke {
            state
                .store
                .revoke_admin_credential(credential, None, protocol::now_ms())
                .await
                .unwrap();
        } else {
            state.begin_shutdown();
        }
        drop(gate);
        let response = tokio::time::timeout(Duration::from_secs(3), request)
            .await
            .unwrap();
        let bytes = axum::body::to_bytes(response.into_body(), 64 * 1024)
            .await
            .unwrap();
        let replies: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(replies[0]["id"], 1);
        assert!(replies[0]["result"].is_object());
        if revoke {
            assert!(replies[0]["result"].get("isError").is_none());
        }
        assert_eq!(
            state
                .store
                .list_tasks(Default::default())
                .await
                .unwrap()
                .total_tasks,
            0
        );
        assert_eq!(replies[1]["id"], 2);
        assert!(replies[1]["error"].is_object());
        assert_eq!(state.command_permits.available_permits(), capacity);
    }
}

/// Whether an `ApiError` is the `409 StaleWrite` a superseded connection receives.
fn is_stale_write<T>(result: Result<T, ApiError>) -> bool {
    matches!(
        result,
        Err(ref error)
            if error.status() == axum::http::StatusCode::CONFLICT
                && error.code() == "StaleWrite"
    )
}

/// A request whose connection was superseded before its mutation is rejected at the
/// mutation boundary, even though it passed the earlier, unfenced check.
#[tokio::test]
async fn a_superseded_connection_cannot_commit_under_the_fence() {
    let state = state();
    let worker = WorkerId::new("0000000000000000").unwrap();
    state
        .register_connection(worker.clone(), live("conn_old"))
        .await;
    // The handler's early check passes for the old token.
    assert!(state.is_current_connection(&worker, "conn_old"));
    // A newer session installs itself before the old request reaches its mutation.
    state
        .register_connection(worker.clone(), live("conn_new"))
        .await;

    let result = fenced_write(&state, &worker, Some("conn_old"), || async {
        Ok::<_, ApiError>("committed")
    })
    .await;
    assert!(
        is_stale_write(result),
        "the superseded request commits nothing"
    );
}

/// The fence is held across the mutation, so connection replacement cannot interleave
/// between the token check and the Store write.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn connection_replacement_cannot_interleave_inside_the_fenced_mutation() {
    let state = state();
    let worker = WorkerId::new("0000000000000000").unwrap();
    state
        .register_connection(worker.clone(), live("conn_current"))
        .await;

    let (entered_tx, entered_rx) = oneshot::channel();
    let (release_tx, release_rx) = oneshot::channel();
    let mutation = tokio::spawn({
        let state = state.clone();
        let worker = worker.clone();
        async move {
            fenced_write(&state, &worker, Some("conn_current"), || async move {
                // The mutation has begun while the fence is held.
                let _ = entered_tx.send(());
                let _ = release_rx.await;
                Ok::<_, ApiError>("committed")
            })
            .await
        }
    });
    entered_rx.await.expect("the mutation started");

    // Replacement must block on the same fence, not slip between check and write.
    let mut replacement = tokio::spawn({
        let state = state.clone();
        let worker = worker.clone();
        async move { state.register_connection(worker, live("conn_newer")).await }
    });
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut replacement)
            .await
            .is_err(),
        "connection replacement waits for the in-flight fenced mutation"
    );

    release_tx.send(()).expect("release the mutation");
    assert_eq!(
        mutation.await.unwrap().unwrap(),
        "committed",
        "the current connection's mutation commits"
    );
    // Only after the mutation releases the fence does replacement install the new one.
    replacement.await.expect("replacement completes");
    assert!(state.is_current_connection(&worker, "conn_newer"));
}

/// Both Worker write headers share one reader and one length bound; only an absent or
/// empty connection token retains its established `409 StaleWrite` meaning.
#[test]
fn worker_write_headers_share_one_reader_and_length_bound() {
    let overlong = "x".repeat(MAX_IDEMPOTENCY_KEY_BYTES + 1);
    let mut headers = HeaderMap::new();
    headers.insert("idempotency-key", overlong.parse().unwrap());
    let key = idempotency_key(&headers).unwrap_err();
    assert_eq!(key.status(), axum::http::StatusCode::BAD_REQUEST);
    assert_eq!(key.code(), "BadRequest");

    let mut headers = HeaderMap::new();
    headers.insert(CONNECTION_ID_HEADER, overlong.parse().unwrap());
    let connection = connection_id(&headers).unwrap_err();
    assert_eq!(connection.status(), key.status());
    assert_eq!(connection.code(), key.code());

    assert!(is_stale_write(connection_id(&HeaderMap::new())));
    let mut valid = HeaderMap::new();
    valid.insert(CONNECTION_ID_HEADER, " conn_current ".parse().unwrap());
    assert_eq!(connection_id(&valid).unwrap(), "conn_current");
}

/// Large downloads have their own small pool; a fifth concurrent download is refused with
/// `503` instead of buffering another 128 MiB response behind the command permits.
#[tokio::test]
async fn large_downloads_are_bounded_by_the_download_pool() {
    let state = state();
    let mut held = Vec::new();
    for _ in 0..crate::state::MAX_CONCURRENT_DOWNLOADS {
        held.push(state.download_permits.clone().try_acquire_owned().unwrap());
    }
    let refused = run_download(state.clone(), async { Ok::<_, ApiError>(()) }).await;
    assert!(matches!(
        refused,
        Err(ref error) if error.status() == axum::http::StatusCode::SERVICE_UNAVAILABLE
    ));

    held.pop();
    let (value, permit) = run_download(state.clone(), async { Ok::<_, ApiError>(()) })
        .await
        .unwrap();
    assert_eq!(value, ());
    drop(permit);
}

#[tokio::test]
async fn slow_uploads_use_an_independent_pool_and_downloads_remain_available() {
    use axum::http::StatusCode;
    use tokio::sync::Barrier;

    let state = state();
    let barrier = Arc::new(Barrier::new(crate::state::MAX_CONCURRENT_UPLOADS + 1));
    let mut uploads = Vec::new();
    for _ in 0..crate::state::MAX_CONCURRENT_UPLOADS {
        let state = state.clone();
        let barrier = barrier.clone();
        uploads.push(tokio::spawn(async move {
            run_upload(state, async move {
                barrier.wait().await;
                Ok::<_, ApiError>(())
            })
            .await
        }));
    }
    tokio::time::timeout(Duration::from_secs(2), async {
        while state.upload_permits.available_permits() != 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("four uploads acquire the upload pool");
    assert_eq!(
        state.download_permits.available_permits(),
        crate::state::MAX_CONCURRENT_DOWNLOADS
    );

    let refused = run_upload(state.clone(), async { Ok::<_, ApiError>(()) }).await;
    assert!(matches!(
        refused,
        Err(ref error) if error.status() == StatusCode::SERVICE_UNAVAILABLE
    ));
    let (_, download_permit) = run_download(state.clone(), async { Ok::<_, ApiError>(()) })
        .await
        .expect("slow uploads must not block downloads");
    drop(download_permit);

    barrier.wait().await;
    for upload in uploads {
        let (_, permit) = upload.await.unwrap().unwrap();
        drop(permit);
    }
    assert_eq!(
        state.upload_permits.available_permits(),
        crate::state::MAX_CONCURRENT_UPLOADS
    );
}

/// The permit lives as long as the response body, not just its preparation: a slow client
/// must keep its slot while it drains the buffered bytes.
#[tokio::test]
async fn a_download_permit_is_held_until_its_body_is_dropped() {
    use std::io::{Seek, Write};

    let state = state();
    let mut file = tempfile::tempfile().unwrap();
    let bytes = vec![7u8; 200 * 1024];
    file.write_all(&bytes).unwrap();
    file.rewind().unwrap();
    let permit = state.download_permits.clone().try_acquire_owned().unwrap();
    let response = download_response(
        Download {
            body: DownloadBody::File {
                file,
                length: bytes.len() as u64,
            },
            headers: HeaderMap::new(),
        },
        permit,
    );
    let mut stream = response.into_body().into_data_stream();
    assert_eq!(
        state.download_permits.available_permits(),
        crate::state::MAX_CONCURRENT_DOWNLOADS - 1
    );

    let first = stream.next().await.unwrap().unwrap();
    assert_eq!(first.len(), 64 * 1024);
    // The body still owns the rest (and the permit) after the first frame.
    assert_eq!(
        state.download_permits.available_permits(),
        crate::state::MAX_CONCURRENT_DOWNLOADS - 1
    );

    // Dropping an unread body releases the slot for the next download.
    drop(stream);
    assert_eq!(
        state.download_permits.available_permits(),
        crate::state::MAX_CONCURRENT_DOWNLOADS
    );
}

/// A verified Artifact file rewinds after chunked hashing, streams in 64 KiB frames, and
/// terminates with an error if the file is truncated before the second pass finishes.
#[tokio::test]
async fn artifact_file_download_rewinds_and_detects_a_truncated_second_pass() {
    let state = state();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("artifacts");
    protocol::ensure_private_dir(&root).unwrap();
    let task_id = protocol::TaskId::new("0000000000000001").unwrap();
    let artifact_id = "art_chunked";
    let path = root.join(task_id.as_str()).join(artifact_id);
    let bytes: Vec<u8> = (0..(64 * 1024 * 2 + 17))
        .map(|offset| (offset % 251) as u8)
        .collect();
    protocol::write_private_file_atomic(&path, &bytes).unwrap();
    let metadata = || store::deliverable::ArtifactMetadata {
        name: "chunked.bin".into(),
        media_type: Some("application/octet-stream".into()),
        size_bytes: bytes.len() as u64,
        sha256: protocol::sha256_hex(&bytes),
    };

    let artifact = store::deliverable::read_artifact_file(&root, &task_id, artifact_id, metadata())
        .unwrap()
        .expect("verified artifact");
    let length = artifact.size_bytes;
    let permit = state.download_permits.clone().try_acquire_owned().unwrap();
    let response = download_response(
        Download {
            body: DownloadBody::File {
                file: artifact.file,
                length,
            },
            headers: HeaderMap::new(),
        },
        permit,
    );
    let mut stream = response.into_body().into_data_stream();
    let mut chunk_lengths = Vec::new();
    let mut received = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.expect("complete file stream");
        chunk_lengths.push(chunk.len());
        received.extend_from_slice(&chunk);
    }
    drop(stream);
    assert_eq!(chunk_lengths, vec![64 * 1024, 64 * 1024, 17]);
    assert_eq!(received, bytes);

    let artifact = store::deliverable::read_artifact_file(&root, &task_id, artifact_id, metadata())
        .unwrap()
        .expect("verified artifact");
    let length = artifact.size_bytes;
    std::fs::OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len((64 * 1024 + 17) as u64)
        .unwrap();
    let permit = state.download_permits.clone().try_acquire_owned().unwrap();
    let response = download_response(
        Download {
            body: DownloadBody::File {
                file: artifact.file,
                length,
            },
            headers: HeaderMap::new(),
        },
        permit,
    );
    let mut stream = response.into_body().into_data_stream();
    assert_eq!(stream.next().await.unwrap().unwrap().len(), 64 * 1024);
    assert_eq!(stream.next().await.unwrap().unwrap().len(), 17);
    assert!(stream.next().await.expect("truncation error").is_err());
    assert!(stream.next().await.is_none());
    drop(stream);
    assert_eq!(
        state.download_permits.available_permits(),
        crate::state::MAX_CONCURRENT_DOWNLOADS
    );
}

/// A timed-out preparation keeps its download permit until the detached `spawn_blocking`
/// closure actually exits; Tokio cannot cancel an already-running blocking closure.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_timed_out_download_keeps_capacity_until_its_blocking_work_finishes() {
    let state = state();
    // The blocking closure signals that it started, then waits for the test to release it.
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let work_gate = gate.clone();
    let (started_tx, started_rx) = oneshot::channel();
    let download = async move {
        let blocking = tokio::task::spawn_blocking(move || {
            let _ = started_tx.send(());
            let (lock, cvar) = &*work_gate;
            let mut released = lock.lock().unwrap();
            while !*released {
                released = cvar.wait(released).unwrap();
            }
        });
        blocking.await.map_err(|_| ApiError::internal())?;
        Ok::<_, ApiError>(())
    };

    let result = run_download_with_limit(state.clone(), Duration::from_millis(50), download).await;
    assert!(matches!(
        result,
        Err(ref error) if error.status() == axum::http::StatusCode::REQUEST_TIMEOUT
    ));
    started_rx.await.expect("the blocking closure started");
    assert_eq!(
        state.download_permits.available_permits(),
        crate::state::MAX_CONCURRENT_DOWNLOADS - 1,
        "the timed-out blocking work still holds its permit"
    );

    {
        let (lock, cvar) = &*gate;
        *lock.lock().unwrap() = true;
        cvar.notify_all();
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while state.download_permits.available_permits() != crate::state::MAX_CONCURRENT_DOWNLOADS {
        assert!(
            tokio::time::Instant::now() < deadline,
            "capacity was never released after the blocking work finished"
        );
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
}

#[tokio::test]
async fn slow_json_readers_hold_capacity_until_their_body_is_dropped() {
    let state = state();
    let mut pages = Vec::new();
    for _ in 0..state.read_permits.available_permits() {
        pages.push(
            read_page(&state, async { Ok(Response::new(Body::from("data"))) })
                .await
                .unwrap(),
        );
    }
    let rejected = read_page(&state, async { panic!("overload must not run the read") }).await;
    assert_eq!(
        rejected.unwrap_err().status(),
        axum::http::StatusCode::SERVICE_UNAVAILABLE
    );
    pages.pop();
    assert_eq!(state.read_permits.available_permits(), 1);
}

#[tokio::test]
async fn prepared_get_releases_command_capacity_before_its_body_is_consumed() {
    use axum::http::StatusCode;
    use tower::ServiceExt;

    let (state, admin, _) = command_state().await;
    let capacity = state.command_permits.available_permits();
    let response = build_router(state.clone())
        .oneshot(get_request("/v1/spaces", &admin))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        state.command_permits.available_permits(),
        capacity,
        "a prepared GET must not retain shared command capacity while its body is unread"
    );
    drop(response);
}
