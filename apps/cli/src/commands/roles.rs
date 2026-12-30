//! Execution of Role (Task Blueprint) management commands.

use std::io::Write;

use client::Client;
use protocol::{PutRoleRequest, RoleName, TaskRouting};

use super::{render, runtime};
use crate::args::{CreateCommand, DeleteCommand, RoleUpdate, UpdateCommand};
use crate::output;
use crate::CliError;

pub(super) async fn list<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let list = client.list_roles().await.map_err(runtime)?;
    render(stdout, &list, json, |out| output::role_list(out, &list))
}

pub(super) async fn show<W: Write>(
    client: &Client,
    name: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let name = RoleName::new(&name).map_err(|error| CliError::Usage(error.to_string()))?;
    let role = client.get_role(&name).await.map_err(runtime)?;
    render(stdout, &role, json, |out| output::role_record(out, &role))
}

pub(super) async fn create<W: Write>(
    client: &Client,
    command: CreateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let CreateCommand::Role { name, request } = command else {
        return Err(CliError::Runtime(
            "internal error: non-Role create routed to Role execution".into(),
        ));
    };
    let name = RoleName::new(&name).map_err(|error| CliError::Usage(error.to_string()))?;
    let role = client.put_role(&name, &request).await.map_err(runtime)?;
    render(stdout, &role, json, |out| output::role_record(out, &role))
}

pub(super) async fn update<W: Write>(
    client: &Client,
    command: UpdateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let UpdateCommand::Role { name, update } = command else {
        return Err(CliError::Runtime(
            "internal error: non-Role update routed to Role execution".into(),
        ));
    };
    let name = RoleName::new(&name).map_err(|error| CliError::Usage(error.to_string()))?;
    let request = match *update {
        RoleUpdate::Replace(request) => request,
        RoleUpdate::Patch {
            description,
            prompt_key,
            space_id,
            priority,
            tags,
            routing,
            preferred_model,
            timeout_seconds,
            completion_policy,
        } => {
            let current = client.get_role(&name).await.map_err(runtime)?;
            let mut execution = current.execution;
            execution.preferred_model = preferred_model.or(execution.preferred_model);
            execution.timeout_seconds = timeout_seconds.or(execution.timeout_seconds);
            execution.completion_policy = completion_policy.unwrap_or(execution.completion_policy);
            PutRoleRequest {
                name: None,
                description: description.unwrap_or(current.description),
                prompt_key: prompt_key.or(current.prompt_key),
                space_id: space_id.or(current.space_id),
                priority: priority.unwrap_or(current.priority),
                tags: if tags.is_empty() { current.tags } else { tags },
                routing: TaskRouting {
                    required_capabilities: routing
                        .required_capabilities
                        .unwrap_or(current.routing.required_capabilities),
                    preferred_worker_id: routing
                        .preferred_worker_id
                        .unwrap_or(current.routing.preferred_worker_id),
                    preferred_executor_kind: routing
                        .preferred_executor_kind
                        .unwrap_or(current.routing.preferred_executor_kind),
                    preferred_executor_name: routing
                        .preferred_executor_name
                        .unwrap_or(current.routing.preferred_executor_name),
                },
                execution,
            }
        }
    };
    let role = client.put_role(&name, &request).await.map_err(runtime)?;
    render(stdout, &role, json, |out| output::role_record(out, &role))
}

pub(super) async fn delete<W: Write>(
    client: &Client,
    command: DeleteCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let DeleteCommand::Role { name } = command else {
        return Err(CliError::Runtime(
            "internal error: non-Role delete routed to Role execution".into(),
        ));
    };
    let name = RoleName::new(&name).map_err(|error| CliError::Usage(error.to_string()))?;
    let response = client.delete_role(&name).await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::role_removed(out, &response)
    })
}
