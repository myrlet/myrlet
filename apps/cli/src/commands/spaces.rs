//! Execution of Space catalog operations.

use std::io::Write;

use client::Client;
use protocol::{
    CreateSpaceRequest, PutSpaceGrantRequest, SpaceAccessLevel, SpaceId, UpdateSpaceRequest,
};

use super::{parse_worker_id, render, runtime};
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

/// `show space:<id> --grants`: explicit grants for one Space.
pub(super) async fn show_grants<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let list = client
        .list_space_grants(&SpaceId::new(id))
        .await
        .map_err(runtime)?;
    render(stdout, &list, json, |out| {
        output::space_grant_list(out, &list)
    })
}

/// `update space:<id> --grant-worker <worker-id> --access <level>`.
pub(super) async fn grant<W: Write>(
    client: &Client,
    id: String,
    worker_id: String,
    level: SpaceAccessLevel,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let grant = client
        .put_space_grant(
            &SpaceId::new(id),
            &parse_worker_id(&worker_id)?,
            &PutSpaceGrantRequest { level },
        )
        .await
        .map_err(runtime)?;
    render(stdout, &grant, json, |out| output::space_grant(out, &grant))
}

/// `update space:<id> --revoke-worker <worker-id>`.
pub(super) async fn revoke<W: Write>(
    client: &Client,
    id: String,
    worker_id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client
        .delete_space_grant(&SpaceId::new(id), &parse_worker_id(&worker_id)?)
        .await
        .map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::space_grant_removed(out, &response)
    })
}
