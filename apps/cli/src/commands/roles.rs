//! Execution of Role (Task Blueprint) management commands.

use std::io::Write;

use client::Client;
use protocol::RoleName;

use super::{render, runtime};
use crate::args::{CreateCommand, DeleteCommand, UpdateCommand};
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
    let UpdateCommand::Role { name, request } = command else {
        return Err(CliError::Runtime(
            "internal error: non-Role update routed to Role execution".into(),
        ));
    };
    let name = RoleName::new(&name).map_err(|error| CliError::Usage(error.to_string()))?;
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
