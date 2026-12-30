//! Task reads with global or claim- and Space-scoped visibility.

use axum::extract::{Path, Query, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use axum::Json;
use protocol::{TaskReadResponse, WorkerId};
use serde::Serialize;

use crate::auth::authenticate;
use crate::error::ApiError;
use crate::http::freshness::TaskFreshness;
use crate::http::{ids, query, read_page};
use crate::state::{now_ms, HubState};

/// Only global readers may use the unrestricted Store queries.
async fn read_scope(state: &HubState, headers: &HeaderMap) -> Result<Option<WorkerId>, ApiError> {
    let caller = authenticate(state, headers).await?;
    if caller.is_global() {
        return Ok(None);
    }
    caller.worker_scope().map(Some)
}

/// `GET /v1/tasks`: bounded, filtered, keyset-paginated Task summaries.
///
/// Owner/Admin see every Task; a Worker credential sees only Tasks in Spaces it may read.
/// Filters and `cursor` combine with `AND`; the page stays newest-first by `(createdAtMs, id)`
/// and `nextCursor` continues strictly after the last returned Task.
pub async fn list_tasks(
    State(state): State<HubState>,
    headers: HeaderMap,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let scope = read_scope(&state, &headers).await?;
    read_page(&state, async {
        let request = query::task_list(query)?;
        let mut page = match scope {
            None => state.store.list_tasks(request).await?,
            Some(worker_id) => {
                state
                    .store
                    .list_tasks_for_worker(worker_id, request)
                    .await?
            }
        };
        let freshness = TaskFreshness::capture(&state);
        for task in &mut page.tasks {
            freshness.apply_summary(task);
        }
        Ok(Json(page).into_response())
    })
    .await
}

/// `GET /v1/tasks/{id}`: a global reader gets the full Task; a `worker`-tier credential
/// gets a full Task inside its Space/claim boundary with one-hop related summaries. A Task
/// outside that boundary is concealed as `404`.
pub async fn get_task(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let scope = read_scope(&state, &headers).await?;
    read_page(&state, async {
        let task_id = ids::task_id(task_id)?;
        let read = match scope {
            None => TaskReadResponse::Full {
                task: state.store.get_task(task_id).await?,
                related: Vec::new(),
                related_truncated: false,
            },
            Some(worker_id) => state
                .store
                .worker_task_read(worker_id, task_id)
                .await?
                .ok_or_else(ApiError::not_found)?,
        };
        // Connectivity and control availability are live freshness observations, so the Hub
        // overlays them *after* the Store read. A superseded or removed connection never
        // shows a stale actionable idle.
        let freshness = TaskFreshness::capture(&state);
        Ok(Json(freshness.apply_read(read)).into_response())
    })
    .await
}

/// `GET /v1/tasks/{id}/activity`: a `seq`-ordered Task Activity page.
/// Owner/Admin for any Task; a Worker for its own Task or a readable Space.
pub async fn task_activity(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let scope = read_scope(&state, &headers).await?;
    read_page(&state, async {
        let query::ActivityQuery { after, limit } = query::task_activity(query)?;
        let task_id = ids::task_id(task_id)?;
        let page = match scope {
            None => Some(state.store.task_activity(task_id, after, limit).await?),
            Some(worker_id) => {
                state
                    .store
                    .worker_task_activity(worker_id, task_id, after, limit)
                    .await?
            }
        };
        concealed(page)
    })
    .await
}

/// `GET /v1/tasks/{id}/rounds`: an ascending, bounded page of Round summaries.
///
/// Full read authorization: Owner/Admin for any Task; a Worker for its own Task or a
/// readable Space. Rounds are never exposed to a related-only projection.
pub async fn task_rounds(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let scope = read_scope(&state, &headers).await?;
    read_page(&state, async {
        let query::RoundPageQuery {
            after,
            limit,
            since_ms,
        } = query::round_page(query)?;
        let task_id = ids::task_id(task_id)?;
        let page = match scope {
            None => Some(
                state
                    .store
                    .task_rounds_since(task_id, after, limit, since_ms)
                    .await?,
            ),
            Some(worker_id) => {
                state
                    .store
                    .worker_task_rounds_since(worker_id, task_id, after, limit, since_ms)
                    .await?
            }
        };
        concealed(page)
    })
    .await
}

/// `GET /v1/tasks/{id}/rounds/{number}`: one Round with its Progress and Result text.
pub async fn task_round(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path((task_id, number)): Path<(String, String)>,
) -> Result<Response, ApiError> {
    let scope = read_scope(&state, &headers).await?;
    read_page(&state, async {
        let number = query::round_number(&number)?;
        let task_id = ids::task_id(task_id)?;
        let detail = match scope {
            None => {
                // A missing Round is a `404`; the Store's `NotFound` already maps through.
                Some(state.store.task_round(task_id, number).await?)
            }
            Some(worker_id) => {
                state
                    .store
                    .worker_task_round(worker_id, task_id, number)
                    .await?
            }
        };
        concealed(detail)
    })
    .await
}

/// `GET /v1/tasks/{id}/eligibility`: whether this Task can be claimed, and why not.
///
/// Owner/Admin and a Worker both receive read-only fleet diagnostics. Worker visibility is
/// checked first, and a Task outside that boundary is concealed as `404`.
pub async fn task_eligibility(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
) -> Result<Response, ApiError> {
    let scope = read_scope(&state, &headers).await?;
    read_page(&state, async {
        let task_id = ids::task_id(task_id)?;
        let eligibility = match scope {
            None => Some(
                state
                    .store
                    .task_eligibility_diagnostics(task_id, state.online_map(), now_ms())
                    .await?,
            ),
            Some(worker_id) => {
                state
                    .store
                    .worker_task_eligibility(worker_id, task_id, state.online_map(), now_ms())
                    .await?
            }
        };
        concealed(eligibility)
    })
    .await
}

pub async fn get_task_tree(
    State(state): State<HubState>,
    headers: HeaderMap,
    Path(task_id): Path<String>,
    Query(query): Query<Vec<(String, String)>>,
) -> Result<Response, ApiError> {
    let scope = read_scope(&state, &headers).await?;
    read_page(&state, async {
        let task_id = ids::task_id(task_id)?;
        let tree = match scope {
            None => {
                let query::TreeQuery {
                    direction,
                    max_depth,
                    limit,
                } = query::task_tree(query)?;
                Some(
                    state
                        .store
                        .get_task_tree(task_id, direction, max_depth, limit)
                        .await?,
                )
            }
            Some(worker_id) => {
                // Worker-scoped tree reads are always the anchor Task plus the fixed one-hop
                // related page. Traversal bounds apply only to the global bounded walk, so reject
                // them rather than accept parameters that have no effect.
                query::worker_task_tree(query)?;
                state.store.worker_task_tree(worker_id, task_id).await?
            }
        };
        concealed(tree.map(|mut tree| {
            let freshness = TaskFreshness::capture(&state);
            for task in &mut tree.tasks {
                freshness.apply_record(task);
            }
            tree
        }))
    })
    .await
}

/// Map an optional Worker-scoped read to JSON, concealing an out-of-scope Task as `404`.
fn concealed<T: Serialize>(value: Option<T>) -> Result<Response, ApiError> {
    value
        .map(|value| Json(value).into_response())
        .ok_or_else(ApiError::not_found)
}
