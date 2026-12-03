//! Execution of the `workspaces` catalog commands.

use std::io::Write;

use myrlet_client::Client;
use myrlet_protocol::{CreateWorkspaceRequest, UpdateWorkspaceRequest, WorkspaceId};

use super::{render, runtime};
use crate::args::WorkspacesCommand;
use crate::output;
use crate::CliError;

type NativeClient = Client;

pub(super) async fn execute<W: Write>(
    client: &NativeClient,
    command: WorkspacesCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        WorkspacesCommand::List => {
            let list = client.list_workspaces().await.map_err(runtime)?;
            render(stdout, &list, json, |out| {
                output::workspace_list(out, &list)
            })
        }
        WorkspacesCommand::Show { id } => {
            let workspace = client
                .get_workspace(&WorkspaceId::new(id))
                .await
                .map_err(runtime)?;
            render(stdout, &workspace, json, |out| {
                output::workspace_record(out, &workspace)
            })
        }
        WorkspacesCommand::Add { id, name, prompt } => {
            let request = CreateWorkspaceRequest {
                id: WorkspaceId::new(id),
                name,
                prompt,
            };
            let workspace = client.create_workspace(&request).await.map_err(runtime)?;
            render(stdout, &workspace, json, |out| {
                output::workspace_record(out, &workspace)
            })
        }
        WorkspacesCommand::Update { id, name, prompt } => {
            let request = UpdateWorkspaceRequest { name, prompt };
            let workspace = client
                .update_workspace(&WorkspaceId::new(id), &request)
                .await
                .map_err(runtime)?;
            render(stdout, &workspace, json, |out| {
                output::workspace_record(out, &workspace)
            })
        }
        WorkspacesCommand::Remove { id } => {
            let response = client
                .delete_workspace(&WorkspaceId::new(id))
                .await
                .map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::workspace_removed(out, &response)
            })
        }
    }
}
