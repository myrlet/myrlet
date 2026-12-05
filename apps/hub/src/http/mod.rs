//! Hub HTTP router, ingress bounds, and the auth-before-body JSON reader.

use std::future::Future;
use std::time::Duration;

use axum::body::Body;
use axum::http::HeaderMap;
use axum::routing::{delete, get, post, put};
use axum::Router;
use futures::StreamExt;
use myrlet_protocol::{WorkerId, CONNECTION_ID_HEADER};
use serde::de::DeserializeOwned;

use crate::config::REQUEST_TIMEOUT_MS;
use crate::error::ApiError;
use crate::state::HubState;

pub mod capabilities;
pub mod context;
pub mod events;
pub mod reports;
pub mod settings;
pub mod stats;
pub mod tasks;
pub mod ui;
pub mod workers;
pub mod workspaces;

/// Upper bound of an accepted `Idempotency-Key` or `Myrlet-Connection-Id` value.
const MAX_IDEMPOTENCY_KEY_BYTES: usize = 200;
const HEADER_TOO_LONG: &str = "a request header value exceeds the maximum length";

/// Build the complete V1 Hub router from the shared state.
pub fn build_router(state: HubState) -> Router {
    Router::new()
        .route("/health", get(workers::health))
        .route("/v1/health", get(workers::health))
        .route("/v1/pair", post(workers::pair_worker))
        .route("/v1/snapshot", get(events::snapshot))
        .route("/v1/stats", get(stats::stats))
        .route("/v1/events", get(events::events))
        .route("/v1/tasks", get(tasks::list_tasks).post(tasks::create_task))
        .route(
            "/v1/tasks/:id",
            get(tasks::get_task).post(tasks::update_task),
        )
        .route("/v1/tasks/:id/tree", get(tasks::get_task_tree))
        .route("/v1/tasks/:id/cancel", post(tasks::cancel_task))
        .route("/v1/tasks/:id/finish", post(tasks::finish_task))
        .route("/v1/tasks/:id/owner", post(tasks::take_ownership))
        .route("/v1/tasks/:id/eligibility", get(tasks::task_eligibility))
        .route("/v1/tasks/:id/activity", get(tasks::task_activity))
        .route("/v1/tasks/:id/archive", get(tasks::task_archive))
        .route(
            "/v1/tasks/:id/deliverable/artifacts/:artifact_id",
            get(tasks::task_artifact),
        )
        .route("/v1/task-bundles/import", post(tasks::import_bundle))
        .route(
            "/v1/capabilities",
            get(capabilities::list_capabilities).post(capabilities::add_capability),
        )
        .route(
            "/v1/capabilities/:name",
            delete(capabilities::remove_capability),
        )
        .route("/v1/prompts", get(context::list_prompts))
        .route(
            "/v1/prompts/:name",
            get(context::get_prompt).put(context::put_prompt),
        )
        .route("/v1/skills", get(context::list_skills))
        .route(
            "/v1/skills/:name",
            get(context::get_skill).put(context::put_skill),
        )
        .route(
            "/v1/bindings/:scope",
            get(context::get_bindings).put(context::set_bindings),
        )
        .route(
            "/v1/workspaces",
            get(workspaces::list_workspaces).post(workspaces::create_workspace),
        )
        .route(
            "/v1/workspaces/:id",
            get(workspaces::get_workspace)
                .patch(workspaces::update_workspace)
                .delete(workspaces::remove_workspace),
        )
        .route(
            "/v1/enrollment-codes",
            post(workers::create_enrollment_code),
        )
        .route("/v1/workers", get(workers::list_workers))
        .route("/v1/workers/connect", get(crate::ws::connect_worker))
        .route("/v1/workers/claim", post(workers::claim_task))
        .route(
            "/v1/workers/:id",
            get(workers::get_worker).patch(workers::update_worker),
        )
        .route("/v1/workers/:id/rotate", post(workers::rotate_worker))
        .route("/v1/workers/:id/revoke", post(workers::revoke_worker))
        .route("/v1/workers/:id/approve", post(workers::approve_worker))
        .route(
            "/v1/settings/security-trust",
            get(settings::read_settings).patch(settings::update_settings),
        )
        .route(
            "/v1/worker/tasks/:task_id/progress",
            post(reports::report_progress),
        )
        .route(
            "/v1/worker/tasks/:task_id/finish",
            post(reports::report_finish),
        )
        .route(
            "/v1/worker/tasks/:task_id/result",
            get(reports::read_result).post(reports::report_result),
        )
        .route(
            "/v1/worker/tasks/:task_id/activity",
            post(reports::report_activity),
        )
        .route(
            "/v1/worker/tasks/:task_id/archive/chunks",
            post(reports::report_archive_chunk),
        )
        .route(
            "/v1/worker/tasks/:task_id/archive/finalize",
            post(reports::report_archive_finalize),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id",
            put(reports::register_artifact).delete(reports::delete_artifact),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id/chunks",
            post(reports::report_artifact_chunk),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/artifacts/:artifact_id/finalize",
            post(reports::finalize_artifact),
        )
        .route(
            "/v1/worker/tasks/:task_id/deliverable/links/:link_id",
            put(reports::register_link).delete(reports::delete_link),
        )
        .method_not_allowed_fallback(|| async { ApiError::method_not_allowed() })
        .fallback(ui::serve_ui)
        .with_state(state)
}

/// Authenticate a Task command and read its required `Idempotency-Key`.
///
/// Task coordination is available to the Admin principal and to an `owner`-tier Worker
/// credential; a `worker`-tier credential receives `403`. The returned identity is the
/// coordination credential (`None` for Admin), rechecked at the Store write boundary.
pub(crate) async fn authorize_command(
    state: &HubState,
    headers: &HeaderMap,
) -> Result<(String, Option<myrlet_store::access::CoordinationCredential>), ApiError> {
    let caller = crate::auth::require_global_reader(state, headers).await?;
    let credential = caller
        .worker_id()
        .map(|worker_id| {
            let bearer = crate::auth::extract_bearer(headers).ok_or_else(ApiError::unauthorized)?;
            Ok::<_, ApiError>(myrlet_store::access::CoordinationCredential::new(
                worker_id.clone(),
                bearer,
            ))
        })
        .transpose()?;
    Ok((idempotency_key(headers)?, credential))
}

fn idempotency_key(headers: &HeaderMap) -> Result<String, ApiError> {
    let value = header_text(headers, "idempotency-key");
    if value.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(ApiError::bad_request(HEADER_TOO_LONG));
    }
    if value.is_empty() {
        return Err(ApiError::bad_request(
            "a non-empty Idempotency-Key header is required",
        ));
    }
    Ok(value.to_owned())
}

/// Read the `Myrlet-Connection-Id` header a Worker HTTP write must carry.
pub(crate) fn connection_id(headers: &HeaderMap) -> Result<String, ApiError> {
    let value = header_text(headers, CONNECTION_ID_HEADER);
    if value.len() > MAX_IDEMPOTENCY_KEY_BYTES {
        return Err(ApiError::bad_request(HEADER_TOO_LONG));
    }
    if value.is_empty() {
        return Err(ApiError::stale_write());
    }
    Ok(value.to_owned())
}

/// Read one trim-oriented text header; absent or non-UTF-8 values read as empty.
fn header_text<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default()
        .trim()
}

/// Run one Worker HTTP write's Store mutation under the per-Worker connection fence.
///
/// The fence is the same lock `HubState::register_connection` takes, so this check and the
/// mutation it guards are ordered atomically against a newer connection installing itself:
/// a request that passed an earlier, unfenced check cannot commit after it was superseded.
/// The caller must have read and decoded its request body **before** calling this, so the
/// fence never covers body reading.
pub(crate) async fn fenced_write<T, F, Fut>(
    state: &HubState,
    worker_id: &WorkerId,
    presented_connection_id: &str,
    mutate: F,
) -> Result<T, ApiError>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Result<T, ApiError>>,
{
    state
        .fenced(worker_id, presented_connection_id, mutate)
        .await
        .unwrap_or_else(|| Err(ApiError::stale_write()))
}

/// Buffer and decode one bounded JSON body. Callers authenticate **before** calling this.
pub(crate) async fn read_bounded_json<T: DeserializeOwned>(
    body: Body,
    max_bytes: usize,
) -> Result<T, ApiError> {
    let mut stream = body.into_data_stream();
    let mut buffer = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk =
            chunk.map_err(|_| ApiError::bad_request("the request body could not be read"))?;
        if buffer.len() + chunk.len() > max_bytes {
            return Err(ApiError::payload_too_large());
        }
        buffer.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&buffer)
        .map_err(|_| ApiError::bad_request("the request body is not valid JSON"))
}

/// Run one bounded command under a concurrency permit and the request timeout.
pub(crate) async fn run_bounded<T>(
    state: HubState,
    command: impl Future<Output = Result<T, ApiError>>,
) -> Result<T, ApiError> {
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    let permit = state
        .command_permits
        .clone()
        .try_acquire_owned()
        .map_err(|_| ApiError::service_unavailable())?;
    let timeout = Duration::from_millis(REQUEST_TIMEOUT_MS);
    let outcome = tokio::time::timeout(timeout, command).await;
    drop(permit);
    outcome.map_err(|_| ApiError::request_timeout())?
}

/// Read one bounded JSON body and run it as a command under [`run_bounded`].
///
/// The caller must authenticate **before** calling this, so an unauthenticated request
/// never reaches the body reader; keeping both steps together makes that ordering the only
/// shape the handlers can write.
pub(crate) async fn run_command<Req, Out, F, Fut>(
    state: HubState,
    body: Body,
    max_bytes: usize,
    command: F,
) -> Result<Out, ApiError>
where
    Req: DeserializeOwned,
    F: FnOnce(Req) -> Fut,
    Fut: Future<Output = Result<Out, ApiError>>,
{
    run_bounded(state, async move {
        let request: Req = read_bounded_json(body, max_bytes).await?;
        command(request).await
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::Duration;

    use myrlet_protocol::{MyrletHome, WorkerId};
    use tokio::sync::{mpsc, oneshot};

    use super::*;
    use crate::config::HubConfig;
    use crate::state::{HubState, LiveWorker};

    fn state() -> HubState {
        let home = tempfile::tempdir().unwrap();
        let config = HubConfig {
            bind_addr: "127.0.0.1:0".parse().unwrap(),
            admin_token: "admin".into(),
            home: MyrletHome::resolve(Some(home.path())).unwrap(),
            shutdown_timeout_ms: 1_000,
            ui_enabled: false,
        };
        HubState::new(
            config,
            Arc::new(myrlet_store::HubStore::open_in_memory().unwrap()),
            "hub_test".into(),
        )
    }

    fn live(connection_id: &str) -> LiveWorker {
        let (tx, _rx) = mpsc::channel(1);
        LiveWorker {
            connection_id: connection_id.to_owned(),
            tx,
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
        let worker = WorkerId::new("wkr_000000000000");
        state
            .register_connection(worker.clone(), live("conn_old"))
            .await;
        // The handler's early check passes for the old token.
        assert!(state.is_current_connection(&worker, "conn_old"));
        // A newer session installs itself before the old request reaches its mutation.
        state
            .register_connection(worker.clone(), live("conn_new"))
            .await;

        let result = fenced_write(&state, &worker, "conn_old", || async {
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
        let worker = WorkerId::new("wkr_000000000000");
        state
            .register_connection(worker.clone(), live("conn_current"))
            .await;

        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let mutation = tokio::spawn({
            let state = state.clone();
            let worker = worker.clone();
            async move {
                fenced_write(&state, &worker, "conn_current", || async move {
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
}
