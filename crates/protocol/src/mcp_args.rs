//! Shared MCP JSON-RPC framing helpers, argument DTOs, and validation.
//!
//! Both the CLI stdio server and the Hub Remote MCP endpoint decode the same tool
//! arguments and enforce the same bounds; each transport keeps only its executor.

use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::chat::{CreateSpaceMessageRequest, SpaceMessageCursor};
use crate::document::{DocumentSlot, PutDocumentRequest, DOCUMENT_ID_RULE};
use crate::id::{SpaceId, TaskId, WorkerId};
use crate::inbox::{AnswerMessageRequest, InboxChoice, InboxCursor, InboxDecision};
use crate::mcp::{MCP_LATEST_PROTOCOL_VERSION, MCP_SUPPORTED_PROTOCOL_VERSIONS};
use crate::progress::ProgressStep;
use crate::search::{SearchKind, MAX_SEARCH_LIMIT};
use crate::task::{
    Dependency, TaskDefinition, TaskDefinitionPresence, TaskExecution, TaskHandle, TaskPriority,
    TaskRouting, TaskStatus,
};
use crate::worker_api::ClaimRequest;
use crate::{
    CancelTaskRequest, RoleName, SlotId, TaskArchiveFilter, TaskControlRequest, TaskListQuery,
    MAX_TASK_LIST_LIMIT,
};

/// One generated MCP idempotency/request prefix using 128 random bits.
pub fn random_mcp_id(prefix: &str) -> String {
    let bytes = rand::random::<[u8; 16]>();
    format!("{prefix}{}", crate::hex_lower(bytes))
}

/// Marker for a malformed JSON-RPC request id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidMessageId;

/// Shared JSON-RPC id parser: string or integer ids only.
pub fn message_id(object: &Map<String, Value>) -> Result<Option<Value>, InvalidMessageId> {
    match object.get("id") {
        None => Ok(None),
        Some(Value::String(_)) => Ok(object.get("id").cloned()),
        Some(Value::Number(number)) if number.is_i64() || number.is_u64() => {
            Ok(object.get("id").cloned())
        }
        Some(_) => Err(InvalidMessageId),
    }
}

pub fn request_key(id: &Value) -> Option<String> {
    match id {
        Value::String(value) => Some(format!("s:{value}")),
        Value::Number(number) if number.is_i64() || number.is_u64() => Some(format!("n:{number}")),
        _ => None,
    }
}

pub fn cancelled_request_key(params: Option<&Value>) -> Option<String> {
    let request_id = params?.as_object()?.get("requestId")?;
    request_key(request_id)
}

/// Mandatory best-effort notification disclosure for every MCP transport's `initialize`
/// instructions.
pub const MCP_NOTIFICATION_DISCLOSURE: &str = "All notifications (MCP notifications/message, webhooks, and watch wakes) are best-effort hints: delivery and current state are not guaranteed, so before taking action call authoritative read-only tools such as myrlet_owner_brief, myrlet_show_task, or myrlet_list_tasks to confirm state.";

/// Shared MCP `initialize` result with server-specific name/instructions.
///
/// Advertises the standard `logging` capability because both transports emit
/// `notifications/message` hints to non-Worker callers.
pub fn initialize_result(
    server_name: &str,
    instructions: &str,
    params: Option<&Value>,
) -> Result<Value, (i64, String)> {
    initialize_result_with_capabilities(server_name, instructions, params, true, false)
}

/// Shared MCP `initialize` result, optionally advertising the standard `logging`
/// and Remote MCP `events` capabilities. Worker-only callers advertise neither.
pub fn initialize_result_with_capabilities(
    server_name: &str,
    instructions: &str,
    params: Option<&Value>,
    advertise_logging: bool,
    advertise_events: bool,
) -> Result<Value, (i64, String)> {
    let protocol_version = match params {
        None | Some(Value::Null) => MCP_LATEST_PROTOCOL_VERSION,
        Some(Value::Object(params)) => params
            .get("protocolVersion")
            .and_then(Value::as_str)
            .filter(|version| MCP_SUPPORTED_PROTOCOL_VERSIONS.contains(version))
            .unwrap_or(MCP_LATEST_PROTOCOL_VERSION),
        Some(_) => return Err((-32602, "initialize params must be an object".to_owned())),
    };
    let mut capabilities = serde_json::json!({ "tools": { "listChanged": false } });
    if advertise_logging {
        capabilities["logging"] = serde_json::json!({});
    }
    if advertise_events {
        capabilities["events"] = serde_json::json!({});
    }
    Ok(serde_json::json!({
        "protocolVersion": protocol_version,
        "capabilities": capabilities,
        "serverInfo": { "name": server_name, "version": env!("CARGO_PKG_VERSION") },
        "instructions": instructions,
    }))
}

/// Parse the `tools/call` params object shape without tool-existence checks.
pub fn tool_call_parameters(
    params: Option<&Value>,
) -> Result<(String, Option<Value>), (i64, String)> {
    let Some(Value::Object(params)) = params else {
        return Err((-32602, "tools/call params must be an object".to_owned()));
    };
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err((-32602, "tools/call requires a string name".to_owned()));
    };
    let arguments = match params.get("arguments") {
        None | Some(Value::Null) => None,
        Some(Value::Object(_)) => params.get("arguments").cloned(),
        Some(_) => {
            return Err((
                -32602,
                "tools/call arguments must be a JSON object".to_owned(),
            ))
        }
    };
    Ok((name.to_owned(), arguments))
}

/// Validate the minimal MCP `logging/setLevel` params shape. Both transports emit only
/// `notifications/message` hints and keep no per-level filter, so a valid request is
/// acknowledged with an empty result object.
pub fn logging_set_level(params: Option<&Value>) -> Result<(), (i64, String)> {
    let Some(Value::Object(params)) = params else {
        return Err((
            -32602,
            "logging/setLevel params must be an object".to_owned(),
        ));
    };
    let Some(level) = params.get("level").and_then(Value::as_str) else {
        return Err((
            -32602,
            "logging/setLevel requires a string level".to_owned(),
        ));
    };
    if !matches!(
        level,
        "debug" | "info" | "notice" | "warning" | "error" | "critical" | "alert" | "emergency"
    ) {
        return Err((
            -32602,
            "logging/setLevel level must be debug, info, notice, warning, error, critical, alert, or emergency"
                .to_owned(),
        ));
    }
    Ok(())
}

pub fn parse_arguments<T: DeserializeOwned>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|error| format!("invalid arguments: {error}"))
}

pub fn success_response(id: Value, result: Value) -> Value {
    serde_json::json!({ "jsonrpc": "2.0", "id": id, "result": result })
}

pub fn error_response(id: Value, code: i64, message: impl Into<String>) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into() },
    })
}

pub fn error_response_with_data(
    id: Value,
    code: i64,
    message: impl Into<String>,
    data: Value,
) -> Value {
    serde_json::json!({
        "jsonrpc": "2.0",
        "id": id,
        "error": { "code": code, "message": message.into(), "data": data },
    })
}

pub fn tool_result(text: String, is_error: bool) -> Value {
    let mut result = serde_json::json!({
        "content": [{ "type": "text", "text": text }],
    });
    if is_error {
        result["isError"] = Value::Bool(true);
    }
    result
}

pub fn parse_space(raw: &str) -> Result<SpaceId, String> {
    if !crate::is_space_id(raw) {
        return Err(format!(
            "a Space ID must be an ASCII token of at most 64 characters, got {raw:?}"
        ));
    }
    Ok(SpaceId::new(raw))
}

pub fn parse_request_id(raw: Option<String>) -> Result<String, String> {
    match raw {
        Some(id) if !crate::valid_control_request_id(&id) => {
            Err("request_id must be 1..=64 characters of [A-Za-z0-9_-]".to_owned())
        }
        Some(id) => Ok(id),
        None => Ok(random_mcp_id("mcp_")),
    }
}

pub fn bounded_limit(
    limit: Option<usize>,
    min: usize,
    max: usize,
    name: &str,
) -> Result<(), String> {
    if let Some(limit) = limit {
        if !(min..=max).contains(&limit) {
            return Err(format!(
                "{name} must be between {min} and {max}, got {limit}"
            ));
        }
    }
    Ok(())
}

pub fn validate_doc_id(raw: &str) -> Result<(), String> {
    DocumentSlot::parse(raw)
        .map(|_| ())
        .ok_or_else(|| format!("{DOCUMENT_ID_RULE}, got {raw:?}"))
}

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
        let archived = match self.archived.as_deref() {
            None => TaskArchiveFilter::Include,
            Some(raw) => TaskArchiveFilter::parse(raw)
                .ok_or_else(|| "archived must be include, exclude, or only".to_owned())?,
        };
        let limit = match default_limit {
            Some(default) => Some(self.limit.unwrap_or(default)),
            None => self.limit,
        };
        Ok(TaskListQuery {
            status: self.status,
            parent_task_id: self.parent_task_id,
            space_id: self.space_id.as_deref().map(parse_space).transpose()?,
            claimed_worker_id: self.claimed_worker_id,
            owner_worker_id: self.owner_worker_id,
            archived,
            limit,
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
            kind: Default::default(),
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

impl AppendTaskArgs {
    pub fn into_request(self) -> Result<(TaskId, TaskControlRequest), String> {
        let request = TaskControlRequest::Append {
            request_id: parse_request_id(self.request_id)?,
            message: self.message,
            after_round: self.after_round,
        };
        request.validate().map_err(|error| error.to_string())?;
        Ok((self.task_id, request))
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
            request_id: parse_request_id(self.request_id)?,
        };
        request.validate().map_err(|error| error.to_string())?;
        Ok((self.task_id, request))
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ChatPostArgs {
    pub space_id: String,
    pub message: String,
    pub from_task_id: Option<TaskId>,
    pub intent: Option<String>,
    #[serde(default)]
    pub choices: Vec<InboxChoice>,
    pub idempotency_key: Option<String>,
}

impl ChatPostArgs {
    pub fn into_request(
        self,
    ) -> Result<(SpaceId, CreateSpaceMessageRequest, Option<String>), String> {
        let space_id = parse_space(&self.space_id)?;
        let decision = match self.intent.as_deref().unwrap_or("notice") {
            "notice" => {
                if !self.choices.is_empty() {
                    return Err("choices requires intent decision".to_owned());
                }
                None
            }
            "decision" => {
                for choice in &self.choices {
                    if choice.id.trim().is_empty() || choice.label.trim().is_empty() {
                        return Err("a choice requires a nonblank id and label".to_owned());
                    }
                }
                Some(InboxDecision {
                    choices: self.choices,
                })
            }
            _ => return Err("intent must be notice or decision".to_owned()),
        };
        let request = CreateSpaceMessageRequest {
            markdown: self.message,
            from_task_id: self.from_task_id,
            decision,
        };
        Ok((space_id, request, self.idempotency_key))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ChatListArgs {
    pub space_id: String,
    pub limit: Option<u8>,
    pub before: Option<String>,
}

impl ChatListArgs {
    pub fn into_parts(self) -> Result<(SpaceId, Option<u8>, Option<SpaceMessageCursor>), String> {
        let space_id = parse_space(&self.space_id)?;
        bounded_limit(
            self.limit.map(usize::from),
            1,
            crate::chat::MAX_SPACE_MESSAGE_LIMIT,
            "limit",
        )?;
        let before = self
            .before
            .map(|raw| {
                SpaceMessageCursor::decode(&raw)
                    .ok_or_else(|| "before is not a Space Chat cursor this Hub issued".to_owned())
            })
            .transpose()?;
        Ok((space_id, self.limit, before))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ListMessagesArgs {
    pub limit: Option<u8>,
    pub cursor: Option<String>,
}

impl ListMessagesArgs {
    pub fn into_parts(self) -> Result<(Option<u8>, Option<InboxCursor>), String> {
        bounded_limit(
            self.limit.map(usize::from),
            1,
            crate::inbox::MAX_INBOX_LIMIT,
            "limit",
        )?;
        let cursor = self
            .cursor
            .map(|raw| {
                InboxCursor::decode(&raw)
                    .ok_or_else(|| "cursor is not a cursor this Hub issued".to_owned())
            })
            .transpose()?;
        Ok((self.limit, cursor))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct AnswerMessageArgs {
    pub message_id: String,
    pub choice_id: Option<String>,
    pub text: Option<String>,
    pub idempotency_key: Option<String>,
}

impl AnswerMessageArgs {
    pub fn into_parts(self) -> Result<(String, AnswerMessageRequest, Option<String>), String> {
        if !crate::is_message_id(&self.message_id) {
            return Err("message_id must be msg_ followed by 32 lowercase hex digits".to_owned());
        }
        let request = match (self.choice_id, self.text) {
            (Some(choice_id), None) => AnswerMessageRequest {
                choice_id: Some(choice_id),
                text: None,
            },
            (None, Some(text)) => AnswerMessageRequest {
                choice_id: None,
                text: Some(text),
            },
            _ => return Err("answer requires exactly one of choice_id or text".to_owned()),
        };
        Ok((self.message_id, request, self.idempotency_key))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ShowDocArgs {
    pub doc_id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct UpdateDocArgs {
    pub doc_id: String,
    pub markdown: String,
    pub expected_revision: u64,
}

impl UpdateDocArgs {
    pub fn into_request(self) -> Result<(String, PutDocumentRequest), String> {
        validate_doc_id(&self.doc_id)?;
        Ok((
            self.doc_id,
            PutDocumentRequest {
                markdown: self.markdown,
                expected_revision: self.expected_revision,
            },
        ))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct SearchArgs {
    pub query: String,
    pub space_id: Option<String>,
    pub kind: Option<SearchKind>,
    pub limit: Option<u8>,
}

pub struct SearchArguments {
    pub query: String,
    pub space: Option<SpaceId>,
    pub kind: Option<SearchKind>,
    pub limit: Option<usize>,
}

impl SearchArgs {
    pub fn into_parts(self) -> Result<SearchArguments, String> {
        let space = self.space_id.as_deref().map(parse_space).transpose()?;
        bounded_limit(self.limit.map(usize::from), 1, MAX_SEARCH_LIMIT, "limit")?;
        Ok(SearchArguments {
            query: self.query,
            space,
            kind: self.kind,
            limit: self.limit.map(usize::from),
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct WatchAttentionArgs {
    pub space_id: Option<String>,
    pub timeout_seconds: Option<u64>,
}

impl WatchAttentionArgs {
    pub fn into_parts(self) -> Result<(Option<SpaceId>, u64), String> {
        let space = self.space_id.as_deref().map(parse_space).transpose()?;
        let timeout = self.timeout_seconds.unwrap_or(300);
        if !(1..=86_400).contains(&timeout) {
            return Err(format!(
                "timeout_seconds must be between 1 and 86400, got {timeout}"
            ));
        }
        Ok((space, timeout))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EmptyArgs {}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct OwnerBriefArgs {
    pub inbox_cursor: Option<String>,
}

impl OwnerBriefArgs {
    /// Validate and decode the optional continuation cursor for older Inbox scanning.
    pub fn into_cursor(self) -> Result<Option<InboxCursor>, String> {
        self.inbox_cursor
            .map(|raw| {
                InboxCursor::decode(&raw).ok_or_else(|| {
                    "inbox_cursor must be a valid Inbox cursor returned by a previous owner brief"
                        .to_owned()
                })
            })
            .transpose()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ClaimTaskArgs {
    pub task_id: Option<TaskId>,
    pub slot_id: Option<String>,
    #[serde(default)]
    pub capabilities: Vec<String>,
    pub executor_kind: Option<crate::ExecutorKind>,
}

impl ClaimTaskArgs {
    pub fn into_request(self) -> Result<ClaimRequest, String> {
        let slot_id = self
            .slot_id
            .map(|raw| {
                let id = SlotId::new(raw);
                if id.index().is_some() {
                    Ok(id)
                } else {
                    Err("slot_id must be slot-1 through slot-256".to_owned())
                }
            })
            .transpose()?;
        Ok(ClaimRequest {
            task_id: self.task_id,
            slot_id,
            executor_kind: self.executor_kind,
            capabilities: self.capabilities,
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ReportProgressArgs {
    pub task_id: TaskId,
    #[serde(alias = "roundNumber")]
    pub round_number: Option<u32>,
    #[serde(alias = "steps")]
    pub progress: Vec<ProgressStep>,
    pub observed_at_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct ReportResultArgs {
    pub task_id: TaskId,
    #[serde(alias = "roundNumber")]
    pub round_number: Option<u32>,
    #[serde(alias = "result", alias = "result_text")]
    pub text: Option<String>,
    #[serde(default)]
    pub clear: bool,
    pub usage: Option<crate::Usage>,
    pub observed_at_ms: Option<i64>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct RegisterLinkArgs {
    pub task_id: TaskId,
    pub url: String,
    pub title: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub struct SettleTaskArgs {
    pub task_id: TaskId,
    #[serde(alias = "status")]
    pub outcome: String,
    pub diagnostic: Option<String>,
    pub round_number: Option<u32>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::inbox::InboxDecision;

    #[test]
    fn list_task_limit_uses_the_shared_http_bound() {
        let args = |limit| ListTasksArgs {
            limit,
            status: None,
            parent_task_id: None,
            space_id: None,
            claimed_worker_id: None,
            owner_worker_id: None,
            archived: None,
            cursor: None,
        };
        assert_eq!(
            args(Some(MAX_TASK_LIST_LIMIT))
                .into_query(None)
                .unwrap()
                .limit,
            Some(MAX_TASK_LIST_LIMIT)
        );
        assert_eq!(
            args(Some(MAX_TASK_LIST_LIMIT + 1))
                .into_query(None)
                .unwrap_err(),
            format!("limit must be between 1 and {MAX_TASK_LIST_LIMIT}, got 2001")
        );
        assert_eq!(
            args(Some(10))
                .into_query(Some(crate::DEFAULT_TASK_LIST_LIMIT))
                .unwrap()
                .limit,
            Some(10)
        );
        assert_eq!(
            args(None)
                .into_query(Some(crate::DEFAULT_TASK_LIST_LIMIT))
                .unwrap()
                .limit,
            Some(crate::DEFAULT_TASK_LIST_LIMIT)
        );
    }

    #[test]
    fn chat_decision_choices_use_the_shared_inbox_choice_shape() {
        let (_, request, _) = ChatPostArgs {
            space_id: "general".into(),
            message: "pick one".into(),
            from_task_id: None,
            intent: Some("decision".into()),
            choices: vec![InboxChoice {
                id: "a".into(),
                label: "Option A".into(),
            }],
            idempotency_key: None,
        }
        .into_request()
        .unwrap();
        assert_eq!(
            request.decision,
            Some(InboxDecision {
                choices: vec![InboxChoice {
                    id: "a".into(),
                    label: "Option A".into(),
                }],
            })
        );
        let rejected = serde_json::from_str::<ChatPostArgs>(
            r#"{"space_id":"general","message":"m","intent":"decision","choices":[{"id":"a","label":"A","extra":1}]}"#,
        );
        assert!(rejected.is_err(), "choices reject unknown fields");
        let notice = ChatPostArgs {
            space_id: "general".into(),
            message: "m".into(),
            from_task_id: None,
            intent: Some("notice".into()),
            choices: vec![InboxChoice {
                id: "a".into(),
                label: "A".into(),
            }],
            idempotency_key: None,
        };
        assert_eq!(
            notice.into_request().unwrap_err(),
            "choices requires intent decision"
        );
    }

    #[test]
    fn logging_set_level_validates_params_and_levels() {
        for level in [
            "debug",
            "info",
            "notice",
            "warning",
            "error",
            "critical",
            "alert",
            "emergency",
        ] {
            assert!(logging_set_level(Some(&serde_json::json!({"level": level}))).is_ok());
        }
        assert_eq!(logging_set_level(None).unwrap_err().0, -32602);
        assert_eq!(
            logging_set_level(Some(&serde_json::json!({"level": 1})))
                .unwrap_err()
                .0,
            -32602
        );
        assert_eq!(
            logging_set_level(Some(&serde_json::json!({"level": "verbose"})))
                .unwrap_err()
                .0,
            -32602
        );
    }
}
