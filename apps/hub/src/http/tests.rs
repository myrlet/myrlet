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

#[tokio::test]
async fn mcp_body_obeys_command_capacity_after_authentication() {
    use axum::extract::State;
    use axum::http::StatusCode;
    let (state, headers, _) = mcp_admin().await;
    let _all = state
        .command_permits
        .try_acquire_many(state.command_permits.available_permits() as u32)
        .unwrap();
    for (headers, expected) in [
        (HeaderMap::new(), StatusCode::UNAUTHORIZED),
        (headers, StatusCode::SERVICE_UNAVAILABLE),
    ] {
        let response = mcp::post_mcp(State(state.clone()), headers, Body::empty()).await;
        assert_eq!(response.status(), expected);
    }
}

#[tokio::test]
async fn mcp_cancellation_returns_the_body_permit() {
    let (state, headers, _) = mcp_admin().await;
    let capacity = state.command_permits.available_permits();
    let body = Body::from_stream(futures::stream::pending::<Result<String, std::io::Error>>());
    let mut request = Box::pin(mcp::post_mcp(
        axum::extract::State(state.clone()),
        headers,
        body,
    ));
    assert!(futures::poll!(&mut request).is_pending());
    assert_eq!(state.command_permits.available_permits(), capacity - 1);
    drop(request);
    assert_eq!(state.command_permits.available_permits(), capacity);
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

/// The permit lives as long as the response body, not just its preparation: a slow client
/// must keep its slot while it drains the buffered bytes.
#[tokio::test]
async fn a_download_permit_is_held_until_its_body_is_dropped() {
    let state = state();
    let permit = state.download_permits.clone().try_acquire_owned().unwrap();
    let response = download_response(
        Download {
            body: DownloadBody::Bytes(vec![7u8; 200 * 1024]),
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
