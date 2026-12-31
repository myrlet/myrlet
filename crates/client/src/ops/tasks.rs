use protocol::{
    ActivityPage, CancelTaskRequest, PendingTaskUpdate, RoundDetail, RoundPage,
    TakeOwnershipRequest, TaskArchiveFilter, TaskBundleImportRequest, TaskBundleImportResponse,
    TaskDefinition, TaskEligibility, TaskId, TaskListQuery, TaskListResponse, TaskReadResponse,
    TaskReceipt, TaskTreeDirection, TaskTreeResponse, TriggerTaskRequest, TriggerTaskResponse,
};

use super::{query_path, Client};
use crate::error::ClientError;

impl Client {
    /// Bounded Task summary page (`GET /v1/tasks`) with optional filters and cursor.
    ///
    /// Readable with either credential. The path is built from the query so a filter value
    /// is carried verbatim; server-side authorization still decides what it may return.
    pub async fn list_tasks(&self, query: &TaskListQuery) -> Result<TaskListResponse, ClientError> {
        let path = query_path("/v1/tasks".to_owned(), |pairs| {
            if let Some(status) = query.status {
                pairs.append_pair("status", status.as_str());
            }
            if let Some(parent) = &query.parent_task_id {
                pairs.append_pair("parentTaskId", parent.as_str());
            }
            if let Some(space_id) = &query.space_id {
                pairs.append_pair("spaceId", space_id.as_str());
            }
            if let Some(worker) = &query.claimed_worker_id {
                pairs.append_pair("claimedWorkerId", worker.as_str());
            }
            if let Some(worker) = &query.owner_worker_id {
                pairs.append_pair("ownerWorkerId", worker.as_str());
            }
            if query.archived != TaskArchiveFilter::Include {
                pairs.append_pair("archived", query.archived.as_str());
            }
            if let Some(cursor) = &query.cursor {
                pairs.append_pair("cursor", cursor);
            }
            if let Some(limit) = query.limit {
                pairs.append_pair("limit", &limit.to_string());
            }
        });
        self.get_json(&path).await
    }

    /// Submit one Task, authorizing it for execution (`POST /v1/tasks`).
    pub async fn create_task(
        &self,
        idempotency_key: &str,
        def: &TaskDefinition,
    ) -> Result<TaskReceipt, ClientError> {
        let response: protocol::SubmitTaskResponse = self
            .write_json(
                reqwest::Method::POST,
                "/v1/tasks",
                Some(idempotency_key),
                &def.submission_json(),
            )
            .await?;
        Ok(response.task)
    }

    /// Create one Task as an editable `draft` without authorizing execution
    /// (`POST /v1/tasks/drafts`).
    pub async fn create_draft(
        &self,
        idempotency_key: &str,
        def: &TaskDefinition,
    ) -> Result<TaskReceipt, ClientError> {
        self.write_json(
            reqwest::Method::POST,
            "/v1/tasks/drafts",
            Some(idempotency_key),
            def,
        )
        .await
    }

    /// Manually release an existing draft Task (`POST /v1/tasks/{id}/trigger`).
    ///
    /// The Task ID never changes.
    pub async fn trigger_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        request: &TriggerTaskRequest,
    ) -> Result<TriggerTaskResponse, ClientError> {
        let path = format!("/v1/tasks/{id}/trigger");
        self.write_json(reqwest::Method::POST, &path, Some(idempotency_key), request)
            .await
    }

    /// Submit an atomic Task bundle (`POST /v1/task-bundles/import`).
    pub async fn import_bundle(
        &self,
        idempotency_key: &str,
        req: &TaskBundleImportRequest,
    ) -> Result<TaskBundleImportResponse, ClientError> {
        let path = "/v1/task-bundles/import";
        self.write_json(reqwest::Method::POST, path, Some(idempotency_key), req)
            .await
    }

    /// Read one Task within the credential's visibility (`GET /v1/tasks/{id}`).
    ///
    /// A global reader receives the full record and an empty `related` list; a `worker`-tier
    /// Worker receives the full record plus one-hop related summaries in readable Spaces.
    pub async fn get_task(&self, id: &TaskId) -> Result<TaskReadResponse, ClientError> {
        self.get_json(&format!("/v1/tasks/{id}")).await
    }

    /// Read bounded ancestors or descendants (`GET /v1/tasks/{id}/tree`).
    pub async fn get_task_tree(
        &self,
        id: &TaskId,
        direction: impl Into<Option<TaskTreeDirection>>,
        max_depth: Option<u8>,
        limit: Option<usize>,
    ) -> Result<TaskTreeResponse, ClientError> {
        let path = query_path(format!("/v1/tasks/{id}/tree"), |pairs| {
            if let Some(direction) = direction.into() {
                pairs.append_pair("direction", direction.as_str());
            }
            if let Some(depth) = max_depth {
                pairs.append_pair("maxDepth", &depth.to_string());
            }
            if let Some(limit) = limit {
                pairs.append_pair("limit", &limit.to_string());
            }
        });
        self.get_json(&path).await
    }

    /// Read one Task's claimability diagnostics (`GET /v1/tasks/{id}/eligibility`).
    pub async fn get_task_eligibility(&self, id: &TaskId) -> Result<TaskEligibility, ClientError> {
        self.get_json(&format!("/v1/tasks/{id}/eligibility")).await
    }

    /// Apply edits to an unclaimed Task (`PATCH /v1/tasks/{id}`); no version fence.
    pub async fn update_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        req: &PendingTaskUpdate,
    ) -> Result<TaskReceipt, ClientError> {
        let path = format!("/v1/tasks/{id}");
        self.write_json(reqwest::Method::PATCH, &path, Some(idempotency_key), req)
            .await
    }

    /// Cancel any non-terminal Task (`POST /v1/tasks/{id}/cancel`).
    pub async fn cancel_task(
        &self,
        idempotency_key: &str,
        id: &TaskId,
        req: &CancelTaskRequest,
    ) -> Result<TaskReceipt, ClientError> {
        let path = format!("/v1/tasks/{id}/cancel");
        self.write_json(reqwest::Method::POST, &path, Some(idempotency_key), req)
            .await
    }

    /// Take ownership of a Task (`POST /v1/tasks/{id}/owner`); emits `task.owner_changed`.
    pub async fn take_ownership(
        &self,
        idempotency_key: &str,
        id: &TaskId,
    ) -> Result<TaskReceipt, ClientError> {
        let path = format!("/v1/tasks/{id}/owner");
        self.write_json(
            reqwest::Method::POST,
            &path,
            Some(idempotency_key),
            &TakeOwnershipRequest {},
        )
        .await
    }

    /// Read one page of a Task's Activity timeline (`GET /v1/tasks/{id}/activity`).
    ///
    /// Activity is Task-scoped and is not filtered by Round. `after` is exclusive `seq`,
    /// and `limit` is bounded by the Hub.
    pub async fn get_task_activity(
        &self,
        id: &TaskId,
        after: Option<u64>,
        limit: Option<usize>,
    ) -> Result<ActivityPage, ClientError> {
        let path = page_path(format!("/v1/tasks/{id}/activity"), after, limit);
        self.get_json(&path).await
    }

    /// Read one ascending page of Round summaries (`GET /v1/tasks/{id}/rounds`).
    ///
    /// `after` resumes after the last returned Round number; `limit` defaults to the protocol
    /// default and the Hub clamps it to the maximum page bound.
    pub async fn rounds(
        &self,
        id: &TaskId,
        after: Option<u32>,
        limit: Option<u32>,
    ) -> Result<RoundPage, ClientError> {
        self.rounds_since(id, after, limit, None).await
    }

    /// Read one ascending Round page with an optional inclusive `startedAtMs` lower bound.
    pub async fn rounds_since(
        &self,
        id: &TaskId,
        after: Option<u32>,
        limit: Option<u32>,
        since_ms: Option<i64>,
    ) -> Result<RoundPage, ClientError> {
        let path = query_path(format!("/v1/tasks/{id}/rounds"), |pairs| {
            if let Some(after) = after {
                pairs.append_pair("after", &after.to_string());
            }
            if let Some(limit) = limit {
                pairs.append_pair("limit", &limit.to_string());
            }
            if let Some(since_ms) = since_ms {
                pairs.append_pair("sinceMs", &since_ms.to_string());
            }
        });
        self.get_json(&path).await
    }

    /// Read one Round with its latest Progress and optional Result
    /// (`GET /v1/tasks/{id}/rounds/{number}`).
    pub async fn round(&self, id: &TaskId, number: u32) -> Result<RoundDetail, ClientError> {
        self.get_json(&format!("/v1/tasks/{id}/rounds/{number}"))
            .await
    }
}

fn page_path(
    mut path: String,
    after: Option<impl std::fmt::Display>,
    limit: Option<impl std::fmt::Display>,
) -> String {
    let mut separator = '?';
    if let Some(after) = after {
        path.push_str(&format!("?after={after}"));
        separator = '&';
    }
    if let Some(limit) = limit {
        path.push_str(&format!("{separator}limit={limit}"));
    }
    path
}

#[test]
fn numeric_page_filters_keep_order_and_width() {
    let path = |after: Option<u64>, limit: Option<usize>| page_path("/page".into(), after, limit);
    assert_eq!(path(None, None), "/page");
    assert_eq!(path(None, Some(5)), "/page?limit=5");
    assert_eq!(path(Some(0), None), "/page?after=0");
    assert_eq!(
        path(Some(u64::MAX), Some(usize::MAX)),
        format!("/page?after={}&limit={}", u64::MAX, usize::MAX)
    );
}
