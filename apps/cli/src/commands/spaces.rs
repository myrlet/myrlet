//! Execution of the `spaces` catalog commands.

use std::io::Write;

use myrlet_client::Client;
use myrlet_protocol::{CreateSpaceRequest, UpdateSpaceRequest, SpaceId};

use super::{render, runtime};
use crate::args::SpacesCommand;
use crate::output;
use crate::CliError;

type NativeClient = Client;

pub(super) async fn execute<W: Write>(
    client: &NativeClient,
    command: SpacesCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        SpacesCommand::List => {
            let list = client.list_spaces().await.map_err(runtime)?;
            render(stdout, &list, json, |out| {
                output::space_list(out, &list)
            })
        }
        SpacesCommand::Show { id } => {
            let space = client
                .get_space(&SpaceId::new(id))
                .await
                .map_err(runtime)?;
            render(stdout, &space, json, |out| {
                output::space_record(out, &space)
            })
        }
        SpacesCommand::Add { id, name } => {
            let request = CreateSpaceRequest {
                id: SpaceId::new(id),
                name,
            };
            let space = client.create_space(&request).await.map_err(runtime)?;
            render(stdout, &space, json, |out| {
                output::space_record(out, &space)
            })
        }
        SpacesCommand::Update { id, name } => {
            let request = UpdateSpaceRequest { name };
            let space = client
                .update_space(&SpaceId::new(id), &request)
                .await
                .map_err(runtime)?;
            render(stdout, &space, json, |out| {
                output::space_record(out, &space)
            })
        }
        SpacesCommand::Remove { id } => {
            let response = client
                .delete_space(&SpaceId::new(id))
                .await
                .map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::space_removed(out, &response)
            })
        }
    }
}
