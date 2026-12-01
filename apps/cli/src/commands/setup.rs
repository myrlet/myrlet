//! Execution of the Hub setup/administration commands: `stats`, `policy`,
//! `capabilities`, and the `events watch` stream.

use std::io::Write;

use myrlet_client::{Client, NativeTransport};

use super::watch::watch;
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
        Command::PolicyShow => {
            let settings = client.security_trust().await.map_err(runtime)?;
            render(output::policy(stdout, &settings, json))
        }
        Command::PolicySet { auto_approve } => {
            let request = myrlet_protocol::UpdateSecurityTrustRequest {
                require_worker_approval: auto_approve.map(|enabled| !enabled),
            };
            let stored = client
                .update_security_trust(&request)
                .await
                .map_err(runtime)?;
            render(output::policy(stdout, &stored, json))
        }
        Command::CapabilitiesList => {
            let list = client.list_capabilities().await.map_err(runtime)?;
            render(output::capability_list(stdout, &list, json))
        }
        Command::Stats => {
            let overview = client.stats().await.map_err(runtime)?;
            render(output::stats(stdout, &overview, json))
        }
        Command::CapabilitiesAdd { name, description } => {
            let request = myrlet_protocol::CreateCapabilityRequest { name, description };
            let response = client.create_capability(&request).await.map_err(runtime)?;
            render(output::capability_added(stdout, &response, json))
        }
        Command::CapabilitiesRemove { name } => {
            let response = client.remove_capability(&name).await.map_err(runtime)?;
            render(output::capability_removed(stdout, &response, json))
        }
        Command::EventsWatch { cursor, limit } => watch(client, cursor, limit, json, stdout).await,
        _ => unreachable!("only setup commands reach the setup executor"),
    }
}
