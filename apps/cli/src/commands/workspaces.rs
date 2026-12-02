//! Execution of the `workspaces` catalog commands.

use std::io::Write;

use myrlet_client::{Client, NativeTransport};
use myrlet_protocol::{CreateWorkspaceRequest, UpdateWorkspaceRequest, WorkspaceId};

use super::{render, runtime};
use crate::args::Command;
use crate::output;
use crate::CliError;

type NativeClient = Client<NativeTransport>;

pub(super) async fn execute<W: Write>(
    client: &NativeClient,
    command: Command,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        Command::WorkspacesList => {
            let list = client.list_workspaces().await.map_err(runtime)?;
            render(output::workspace_list(stdout, &list, json))
        }
        Command::WorkspacesShow { id } => {
            let workspace = client
                .get_workspace(&WorkspaceId::new(id))
                .await
                .map_err(runtime)?;
            render(output::workspace_record(stdout, &workspace, json))
        }
        Command::WorkspacesAdd { id, name, prompt } => {
            let request = CreateWorkspaceRequest {
                id: WorkspaceId::new(id),
                name,
                prompt,
            };
            let workspace = client.create_workspace(&request).await.map_err(runtime)?;
            render(output::workspace_record(stdout, &workspace, json))
        }
        Command::WorkspacesUpdate { id, name, prompt } => {
            let request = UpdateWorkspaceRequest { name, prompt };
            let workspace = client
                .update_workspace(&WorkspaceId::new(id), &request)
                .await
                .map_err(runtime)?;
            render(output::workspace_record(stdout, &workspace, json))
        }
        Command::WorkspacesRemove { id } => {
            let response = client
                .delete_workspace(&WorkspaceId::new(id))
                .await
                .map_err(runtime)?;
            render(output::workspace_removed(stdout, &response, json))
        }
        _ => unreachable!("only workspaces commands reach the workspaces executor"),
    }
}
