//! Execution of Space catalog operations.

use std::io::Write;

use myrlet_client::Client;
use myrlet_protocol::{CreateSpaceRequest, SpaceId, UpdateSpaceRequest};

use super::{render, runtime};
use crate::args::UpdateCommand;
use crate::output;
use crate::CliError;

pub(super) async fn list<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let list = client.list_spaces().await.map_err(runtime)?;
    render(stdout, &list, json, |out| output::space_list(out, &list))
}

pub(super) async fn show<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let space = client.get_space(&SpaceId::new(id)).await.map_err(runtime)?;
    render(stdout, &space, json, |out| {
        output::space_record(out, &space)
    })
}

pub(super) async fn create<W: Write>(
    client: &Client,
    id: String,
    name: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let request = CreateSpaceRequest {
        id: SpaceId::new(id),
        name,
    };
    let space = client.create_space(&request).await.map_err(runtime)?;
    render(stdout, &space, json, |out| {
        output::space_record(out, &space)
    })
}

pub(super) async fn update<W: Write>(
    client: &Client,
    command: UpdateCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let UpdateCommand::Space { id, name } = command else {
        return Err(CliError::Runtime(
            "internal error: non-Space update routed to Space execution".into(),
        ));
    };
    let request = UpdateSpaceRequest { name: Some(name) };
    let space = client
        .update_space(&SpaceId::new(id), &request)
        .await
        .map_err(runtime)?;
    render(stdout, &space, json, |out| {
        output::space_record(out, &space)
    })
}

pub(super) async fn delete<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client
        .delete_space(&SpaceId::new(id))
        .await
        .map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::space_removed(out, &response)
    })
}
