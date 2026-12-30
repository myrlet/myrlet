//! Hub-native Remote MCP over Streamable HTTP: authentication, JSON-RPC dispatch, and
//! in-process tool execution.
//!
//! The catalog, input schemas, and tool annotations are shared with the CLI stdio server
//! through `protocol::mcp_*`. Remote calls never make a loopback HTTP request: tools run
//! directly against the Hub's store and service helpers, restricted by `mcp.mode`.

pub(crate) mod config;
pub(crate) mod events;
mod jwt;
pub(crate) mod oauth;
mod tools;

use axum::http::HeaderMap;
use protocol::{
    error_response, initialize_result_with_capabilities, logging_set_level, message_id,
    success_response, tool_call_parameters, tool_result, ApiCredentialTier, McpMode, McpTool,
    RuntimeSettings, MCP_NOTIFICATION_DISCLOSURE,
};
use serde_json::{json, Value};

use crate::auth::extract_bearer;
use crate::error::ApiError;
use crate::http::run_bounded;
use crate::state::HubState;

/// The authenticated Remote MCP caller identity.
#[derive(Clone, PartialEq, Eq)]
pub(crate) enum McpCaller {
    AdminBearer {
        credential_id: String,
        tier: ApiCredentialTier,
    },
    OAuth(jwt::AuthenticatedSubject),
    Worker {
        worker_id: protocol::WorkerId,
        credential: String,
    },
}

impl std::fmt::Debug for McpCaller {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::AdminBearer { .. } => formatter.write_str("AdminBearer"),
            Self::OAuth(subject) => formatter.debug_tuple("OAuth").field(subject).finish(),
            Self::Worker { worker_id, .. } => formatter
                .debug_struct("Worker")
                .field("worker_id", worker_id)
                .field("credential", &"[REDACTED]")
                .finish(),
        }
    }
}

impl McpCaller {
    /// Non-secret idempotency namespace for this caller.
    ///
    /// Admin bearers use the same `credential_id` as HTTP. OAuth uses the stable subject
    /// principal (`sub:` or `email:`), never the bearer token. Workers use their Worker id.
    pub(crate) fn idempotency_scope(&self) -> String {
        match self {
            Self::AdminBearer { credential_id, .. } => credential_id.clone(),
            Self::OAuth(subject) => subject.principal_id.clone(),
            Self::Worker { worker_id, .. } => worker_id.as_str().to_owned(),
        }
    }

    /// Stable non-secret label for diagnostics.
    pub(crate) fn label(&self) -> String {
        match self {
            Self::AdminBearer { .. } => "admin".to_owned(),
            Self::OAuth(subject) => subject
                .subject
                .clone()
                .or_else(|| subject.email.clone())
                .unwrap_or_else(|| "oauth".to_owned()),
            Self::Worker { worker_id, .. } => format!("worker:{}", worker_id.as_str()),
        }
    }

    fn is_worker(&self) -> bool {
        matches!(self, Self::Worker { .. })
    }

    fn is_readonly(&self) -> bool {
        matches!(self, Self::AdminBearer { tier, .. } if tier.is_readonly())
    }

    /// Readonly API credentials see only read-only MCP tools regardless of `mcp.mode`.
    fn effective_mode(&self, mode: McpMode) -> McpMode {
        if self.is_readonly() {
            McpMode::ReadOnly
        } else {
            mode
        }
    }
}

/// Authenticate one Remote MCP bearer token. Only the Authorization header is accepted:
/// OAuth JWTs when configured and, when opted in, a per-device Admin CLI bearer.
pub(crate) async fn authenticate(
    state: &HubState,
    headers: &HeaderMap,
    runtime: &RuntimeSettings,
) -> Result<McpCaller, ApiError> {
    if headers.get(axum::http::header::AUTHORIZATION).is_none() {
        return Err(ApiError::missing_authorization());
    }
    let token = extract_bearer(headers).ok_or_else(ApiError::malformed_authorization)?;
    if runtime.mcp_allow_admin_token.value {
        match state
            .store
            .authenticate_admin_bearer(token.to_string())
            .await
        {
            Ok(Some(admin)) => {
                let credential_id = admin.credential_id.ok_or_else(ApiError::unauthorized)?;
                return Ok(McpCaller::AdminBearer {
                    credential_id,
                    tier: admin.tier,
                });
            }
            Ok(None) | Err(store::StoreError::Unauthorized) => {}
            Err(error) => return Err(ApiError::from(error)),
        }
    }
    // Worker credentials authenticate Worker-execution tools only; this path never grants
    // the Admin/OAuth tool catalog. The caller-specific live-connection fence is enforced
    // by the POST handler, so `GET /mcp` still rejects every Worker bearer with `403`.
    match state.store.authenticate_worker(token.to_string()).await {
        Ok(worker) => {
            return Ok(McpCaller::Worker {
                worker_id: worker.worker_id,
                credential: token.to_owned(),
            });
        }
        Err(store::StoreError::Unauthorized) => {}
        Err(error) => return Err(ApiError::from(error)),
    }
    let Some(verifier) = state.mcp_oauth.as_ref() else {
        return Err(ApiError::unauthorized());
    };
    let subject = verifier
        .verify(
            token,
            &runtime.mcp_oauth_allowed_subjects.value,
            &runtime.mcp_oauth_allowed_emails.value,
        )
        .await
        .map_err(oauth_authentication_error)?;
    Ok(McpCaller::OAuth(subject))
}

fn oauth_authentication_error(error: oauth::VerifyError) -> ApiError {
    if error.is_overloaded() {
        ApiError::service_unavailable()
    } else {
        ApiError::unauthorized()
    }
}

/// Refusal for Worker-execution MCP while that Worker has a live WSS connection.
pub(crate) fn worker_live_connection_error() -> ApiError {
    ApiError::new(
        axum::http::StatusCode::CONFLICT,
        "StaleWrite",
        "a live Worker WSS connection is active; Worker-execution MCP tools are available only in direct-HTTP mode without a live connection",
    )
}

/// Never carry stale authority across a slow request body or a previous long poll.
pub(crate) async fn revalidate_mode(
    state: &HubState,
    headers: &HeaderMap,
    caller: &McpCaller,
    mode: McpMode,
) -> Result<McpMode, ApiError> {
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    let current = state.runtime_settings().await?;
    if authenticate(state, headers, &current).await? != *caller {
        return Err(ApiError::unauthorized());
    }
    if state.is_shutting_down() {
        return Err(ApiError::service_unavailable());
    }
    Ok(current.mcp_mode.value.min(mode))
}

/// Serialize incrementally under the shared budget. None means notifications only.
pub(crate) async fn handle_message(
    state: &HubState,
    headers: &HeaderMap,
    caller: &McpCaller,
    mode: McpMode,
    message: Value,
) -> Result<Option<Vec<u8>>, ApiError> {
    let (batch, entries) = match message {
        Value::Array(entries) if entries.len() > protocol::MCP_MAX_BATCH_ITEMS => {
            return Ok(protocol::reject_mcp_batch(&entries));
        }
        Value::Array(entries) if !entries.is_empty() => (true, entries),
        other => (false, vec![other]),
    };
    let mut responses = protocol::McpResponses::new(batch);
    for (index, entry) in entries.into_iter().enumerate() {
        if !responses.can_dispatch() {
            if let Some(id) = protocol::mcp_reply_id(&entry) {
                responses.skip(id);
            }
            continue;
        }
        // The HTTP handler checked the first item. A previous call can wait for
        // hours; recheck before dispatch without discarding earlier receipts.
        let effective = if index == 0 {
            mode
        } else {
            match revalidate_mode(state, headers, caller, mode).await {
                Ok(mode) => mode,
                Err(error) => {
                    if let Some(id) = protocol::mcp_reply_id(&entry) {
                        responses.push(error_response(id, -32603, error.client_message()));
                    }
                    continue;
                }
            }
        };
        let response = if has_own_command_admission(&entry) {
            handle_single(state, headers, caller, effective, entry).await?
        } else {
            run_bounded(state.clone(), async {
                handle_single(state, headers, caller, effective, entry).await
            })
            .await?
        };
        if let Some(response) = response {
            responses.push(response);
        }
    }
    Ok(responses.finish())
}

/// Long-poll, live-control, detached-relay, and event-verification paths own their short
/// command-permit borrows.
fn has_own_command_admission(entry: &Value) -> bool {
    match entry.get("method").and_then(Value::as_str) {
        Some("events/subscribe") => true,
        Some("tools/call") => entry
            .pointer("/params/name")
            .and_then(Value::as_str)
            .and_then(McpTool::parse)
            .is_some_and(|tool| {
                matches!(
                    tool,
                    McpTool::AppendTask
                        | McpTool::CloseTask
                        | McpTool::WatchAttention
                        | McpTool::AnswerMessage
                        | McpTool::ChatPost
                )
            }),
        _ => false,
    }
}

async fn handle_single(
    state: &HubState,
    headers: &HeaderMap,
    caller: &McpCaller,
    mode: McpMode,
    message: Value,
) -> Result<Option<Value>, ApiError> {
    let object = match message.as_object() {
        Some(object) => object,
        None => {
            return Ok(Some(error_response(Value::Null, -32600, "Invalid Request")));
        }
    };
    let id = match message_id(object) {
        Ok(id) => id,
        Err(_) => return Ok(Some(error_response(Value::Null, -32600, "Invalid Request"))),
    };
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Ok(Some(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
        )));
    }
    let Some(method) = object.get("method").and_then(Value::as_str) else {
        return Ok(Some(error_response(
            id.unwrap_or(Value::Null),
            -32600,
            "Invalid Request",
        )));
    };
    let params = object.get("params");
    let Some(id) = id else {
        // Notifications never receive a JSON-RPC response.
        return Ok(None);
    };
    let response = match method {
        "initialize" => match initialize(params, caller.is_worker()) {
            Ok(result) => Some(success_response(id, result)),
            Err((code, message)) => Some(error_response(id, code, message)),
        },
        "ping" => Some(success_response(id, json!({}))),
        "logging/setLevel" if caller.is_worker() => {
            Some(error_response(id, -32601, "Method not found"))
        }
        "logging/setLevel" => match logging_set_level(params) {
            Ok(()) => Some(success_response(id, json!({}))),
            Err((code, message)) => Some(error_response(id, code, message)),
        },
        "tools/list" => Some(success_response(
            id,
            json!({ "tools": protocol::mcp_tools_for_caller(caller.effective_mode(mode), caller.is_worker()) }),
        )),
        "tools/call" => Some(tool_call(state, caller, mode, id, params).await),
        "events/list" | "events/subscribe" | "events/unsubscribe" => {
            Some(events::handle(state, headers, caller, mode, id, method, params).await?)
        }
        _ => Some(error_response(id, -32601, "Method not found")),
    };
    Ok(response)
}

fn initialize(params: Option<&Value>, worker: bool) -> Result<Value, (i64, String)> {
    let instructions = format!(
        "Use myrlet_* tools to coordinate Tasks, Space Chat, the Inbox, coordinator Documents, attention waits, stats, Workers, and Roles; call myrlet_owner_brief for one compact cross-Space Owner snapshot. The Hub executes these tools in-process under the configured mcp.mode. Before submitting tasks or coordinating in a Space, read doc:space:<space>:memory (standing operating contract) and doc:space:<space>:board (live state). {MCP_NOTIFICATION_DISCLOSURE}"
    );
    // Worker-only callers neither receive live notifications nor create event subscriptions.
    let advertise_notifications = !worker;
    initialize_result_with_capabilities(
        "myrlet-hub",
        &instructions,
        params,
        advertise_notifications,
        advertise_notifications,
    )
}

async fn tool_call(
    state: &HubState,
    caller: &McpCaller,
    mode: McpMode,
    id: Value,
    params: Option<&Value>,
) -> Value {
    let (name, arguments) = match tool_call_parameters(params) {
        Ok(parsed) => parsed,
        Err((code, message)) => return error_response(id, code, message),
    };
    if !protocol::mcp_tool_exists(&name) {
        return error_response(id, -32602, format!("Unknown tool: {name}"));
    }
    let mode = caller.effective_mode(mode);
    let is_worker_tool = protocol::mcp_worker_tool(&name);
    if is_worker_tool != caller.is_worker() {
        return error_response(
            id,
            -32602,
            if is_worker_tool {
                format!("Tool {name} requires an authenticated Worker credential")
            } else {
                format!("Tool {name} is not available to a Worker credential")
            },
        );
    }
    if !mode.allows(&name) {
        return error_response(
            id,
            -32602,
            format!("Tool {name} is not available in mcp.mode {}", mode.as_str()),
        );
    }
    let result = match caller {
        McpCaller::Worker {
            worker_id,
            credential,
        } => tools::worker::call(state, worker_id, credential, &name, arguments).await,
        McpCaller::AdminBearer { .. } | McpCaller::OAuth(_) => {
            let scope = caller.idempotency_scope();
            tools::call(state, &scope, &name, arguments).await
        }
    };
    match result {
        Ok(text) => success_response(id, tool_result(text, false)),
        Err(tools::CallError::UnknownTool(name)) => {
            error_response(id, -32602, format!("Unknown tool: {name}"))
        }
        Err(tools::CallError::Failed(message)) => success_response(id, tool_result(message, true)),
    }
}

#[cfg(test)]
mod tests {
    use super::McpCaller;
    use protocol::WorkerId;

    #[test]
    fn worker_caller_debug_redacts_credential() {
        let caller = McpCaller::Worker {
            worker_id: WorkerId::new("0000000000000000").unwrap(),
            credential: "secret-bearer-token".to_owned(),
        };
        let rendered = format!("{caller:?}");
        assert!(!rendered.contains("secret-bearer-token"), "{rendered}");
        assert!(rendered.contains("[REDACTED]"), "{rendered}");
        assert!(rendered.contains("0000000000000000"), "{rendered}");
    }

    #[test]
    fn idempotency_scope_is_credential_id_or_oauth_principal_not_a_bearer() {
        let admin = McpCaller::AdminBearer {
            credential_id: "adm_device".into(),
            tier: protocol::ApiCredentialTier::Admin,
        };
        assert_eq!(admin.idempotency_scope(), "adm_device");
        let oauth = McpCaller::OAuth(super::jwt::AuthenticatedSubject {
            subject: Some("alice".into()),
            email: Some("alice@example.test".into()),
            principal_id: "sub:alice".into(),
        });
        assert_eq!(oauth.idempotency_scope(), "sub:alice");
        assert!(!oauth.idempotency_scope().contains("bearer"));
    }
}
