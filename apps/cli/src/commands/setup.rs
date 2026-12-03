//! Execution of the Hub setup/administration commands: `stats`, `policy`,
//! `capabilities`, and the `events watch` stream.

use std::io::Write;

use myrlet_client::Client;

use super::watch::watch;
use super::{context, workspaces};
use super::{render, runtime};
use crate::args::SetupCommand;
use crate::output;
use crate::CliError;

type NativeClient = Client;

pub(super) async fn execute<W: Write>(
    client: &NativeClient,
    command: SetupCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        SetupCommand::Workspaces(command) => {
            workspaces::execute(client, command, json, stdout).await
        }
        SetupCommand::Prompts(command) => context::prompts(client, command, json, stdout).await,
        SetupCommand::Skills(command) => context::skills(client, command, json, stdout).await,
        SetupCommand::Bindings(command) => context::bindings(client, command, json, stdout).await,
        SetupCommand::PolicyShow => {
            let settings = client.security_trust().await.map_err(runtime)?;
            render(stdout, &settings, json, |out| {
                output::policy(out, &settings)
            })
        }
        SetupCommand::PolicySet { auto_approve } => {
            let request = myrlet_protocol::UpdateSecurityTrustRequest {
                require_worker_approval: Some(!auto_approve),
            };
            let stored = client
                .update_security_trust(&request)
                .await
                .map_err(runtime)?;
            render(stdout, &stored, json, |out| output::policy(out, &stored))
        }
        SetupCommand::CapabilitiesList => {
            let list = client.list_capabilities().await.map_err(runtime)?;
            render(stdout, &list, json, |out| {
                output::capability_list(out, &list)
            })
        }
        SetupCommand::Stats => {
            let overview = client.stats().await.map_err(runtime)?;
            render(stdout, &overview, json, |out| output::stats(out, &overview))
        }
        SetupCommand::CapabilitiesAdd { name, description } => {
            let request = myrlet_protocol::CreateCapabilityRequest { name, description };
            let response = client.create_capability(&request).await.map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::capability_added(out, &response)
            })
        }
        SetupCommand::CapabilitiesRemove { name } => {
            let response = client.remove_capability(&name).await.map_err(runtime)?;
            render(stdout, &response, json, |out| {
                output::capability_removed(out, &response)
            })
        }
        SetupCommand::EventsWatch { cursor, limit } => {
            watch(client, cursor, limit, json, stdout).await
        }
    }
}
