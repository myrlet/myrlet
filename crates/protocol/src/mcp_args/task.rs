use serde::Deserialize;
use serde_json::Value;

use super::{bounded_limit, control_id, parse_space, INVALID_REQUEST_ID};
use crate::id::{TaskId, WorkerId};
use crate::task::{
    Dependency, TaskDefinition, TaskDefinitionPresence, TaskExecution, TaskHandle, TaskPriority,
    TaskRouting, TaskStatus,
};
use crate::{
    CancelTaskRequest, ControlRequestError, RoleName, TaskArchiveFilter, TaskControlRequest,
    TaskCursor, TaskListQuery, MAX_TASK_LIST_LIMIT,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ListTasksArgs {
    pub limit: Option<usize>,
    pub status: Option<TaskStatus>,
    pub parent_task_id: Option<TaskId>,
    pub space_id: Option<String>,
    pub claimed_worker_id: Option<WorkerId>,
    pub owner_worker_id: Option<WorkerId>,
    pub archived: Option<String>,
    pub cursor: Option<String>,
}

impl ListTasksArgs {
    pub fn into_query(self, default_limit: Option<usize>) -> Result<TaskListQuery, String> {
        bounded_limit(self.limit, 1, MAX_TASK_LIST_LIMIT, "limit")?;
        if self
            .cursor
            .as_deref()
            .is_some_and(|raw| TaskCursor::decode(raw).is_none())
        {
            return Err("cursor is not a cursor this Hub issued".to_owned());
        }
        let archived = match self.archived.as_deref() {
            None => TaskArchiveFilter::Include,
            Some(raw) => TaskArchiveFilter::parse(raw)
                .ok_or_else(|| "archived must be include, exclude, or only".to_owned())?,
        };
        Ok(TaskListQuery {
            status: self.status,
            parent_task_id: self.parent_task_id,
            space_id: self.space_id.as_deref().map(parse_space).transpose()?,
            claimed_worker_id: self.claimed_worker_id,
            owner_worker_id: self.owner_worker_id,
            archived,
            limit: self.limit.or(default_limit),
            cursor: self.cursor,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ShowTaskArgs {
    pub task_id: TaskId,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct SubmitTaskArgs {
    pub title: String,
    pub prompt: Option<String>,
    pub role: Option<RoleName>,
    pub handle: Option<TaskHandle>,
    pub priority: Option<TaskPriority>,
    pub parent_task_id: Option<TaskId>,
    pub source_task_id: Option<TaskId>,
    #[serde(default)]
    pub depends_on: Vec<TaskId>,
    #[serde(default)]
    pub depends_on_idle: Vec<TaskId>,
    pub space_id: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    pub capabilities: Option<Vec<String>>,
    pub input: Option<Value>,
    pub expected_output: Option<Value>,
    #[serde(default)]
    pub external_references: Vec<String>,
    pub preferred_worker_id: Option<WorkerId>,
    pub preferred_executor_kind: Option<crate::ExecutorKind>,
    pub preferred_executor_name: Option<String>,
    pub preferred_model: Option<String>,
    pub timeout_seconds: Option<u64>,
    pub completion_policy: Option<crate::CompletionPolicy>,
    pub idempotency_key: Option<String>,
}

impl SubmitTaskArgs {
    /// Build the Task definition and optional caller-supplied idempotency key.
    pub fn into_definition(self) -> Result<(TaskDefinition, Option<String>), String> {
        let presence = TaskDefinitionPresence {
            space_id: self.space_id.is_some(),
            priority: self.priority.is_some(),
            routing_required_capabilities: self.capabilities.is_some(),
            routing_preferred_worker_id: self.preferred_worker_id.is_some(),
            routing_preferred_executor_kind: self.preferred_executor_kind.is_some(),
            routing_preferred_executor_name: self.preferred_executor_name.is_some(),
            execution_preferred_model: self.preferred_model.is_some(),
            execution_timeout_seconds: self.timeout_seconds.is_some(),
            execution_completion_policy: self.completion_policy.is_some(),
            execution_parameters: false,
        };
        let definition = TaskDefinition {
            client_ref: None,
            parent_task_id: self.parent_task_id,
            source_task_id: self.source_task_id,
            dependencies: self
                .depends_on
                .into_iter()
                .map(Dependency::finished)
                .chain(self.depends_on_idle.into_iter().map(Dependency::idle))
                .collect(),
            space_id: match self.space_id.as_deref() {
                Some(raw) => parse_space(raw)?,
                None => crate::default_space_id(),
            },
            priority: self.priority.unwrap_or_default(),
            tags: self.tags,
            title: self.title,
            prompt: self.prompt.unwrap_or_default(),
            input: self.input,
            expected_output: self.expected_output,
            external_references: self.external_references,
            routing: TaskRouting {
                required_capabilities: self.capabilities.unwrap_or_default(),
                preferred_worker_id: self.preferred_worker_id,
                preferred_executor_kind: self.preferred_executor_kind,
                preferred_executor_name: self.preferred_executor_name,
            },
            execution: TaskExecution {
                preferred_model: self.preferred_model,
                timeout_seconds: self.timeout_seconds,
                completion_policy: self.completion_policy.unwrap_or_default(),
                parameters: serde_json::Map::new(),
            },
            metadata: serde_json::Map::new(),
            role: self.role,
            handle: self.handle,
            presence,
        };
        Ok((definition, self.idempotency_key))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct AppendTaskArgs {
    pub task_id: TaskId,
    pub message: String,
    pub request_id: Option<String>,
    pub after_round: Option<u32>,
}

// Validate once against the same bounds as HTTP, preserving MCP's request_id spelling.
fn validated_control(
    task_id: TaskId,
    request: TaskControlRequest,
) -> Result<(TaskId, TaskControlRequest), String> {
    request.validate().map_err(|error| match error {
        ControlRequestError::RequestId => INVALID_REQUEST_ID.to_owned(),
        other => other.to_string(),
    })?;
    Ok((task_id, request))
}

impl AppendTaskArgs {
    pub fn into_request(self) -> Result<(TaskId, TaskControlRequest), String> {
        let request = TaskControlRequest::Append {
            request_id: control_id(self.request_id),
            message: self.message,
            after_round: self.after_round,
        };
        validated_control(self.task_id, request)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct CloseTaskArgs {
    pub task_id: TaskId,
    pub request_id: Option<String>,
}

impl CloseTaskArgs {
    pub fn into_request(self) -> Result<(TaskId, TaskControlRequest), String> {
        let request = TaskControlRequest::Close {
            request_id: control_id(self.request_id),
        };
        validated_control(self.task_id, request)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct CancelTaskArgs {
    pub task_id: TaskId,
    pub reason: Option<String>,
    pub idempotency_key: Option<String>,
}

impl CancelTaskArgs {
    pub fn into_parts(self) -> (TaskId, CancelTaskRequest, Option<String>) {
        (
            self.task_id,
            CancelTaskRequest {
                reason: self.reason,
            },
            self.idempotency_key,
        )
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct RetryTaskArgs {
    pub task_id: TaskId,
    pub idempotency_key: Option<String>,
}
