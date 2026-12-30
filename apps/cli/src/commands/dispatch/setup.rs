//! Hub dispatch for capabilities, policy, runtime settings, and statistics.

use std::io::Write;

use client::Client;

use super::super::{brief, setup};
use super::hub::not_dispatched;
use crate::args::{Command, CreateCommand, DeleteCommand, ListCommand, ShowCommand, UpdateCommand};
use crate::CliError;

pub(super) async fn execute<W: Write>(
    client: &Client,
    command: Command,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        Command::List(ListCommand::Capabilities) => {
            setup::capabilities_list(client, json, stdout).await
        }
        Command::Create(CreateCommand::Capability { name, description }) => {
            setup::capability_create(client, name, description, json, stdout).await
        }
        Command::Delete(DeleteCommand::Capability { name }) => {
            setup::capability_delete(client, name, json, stdout).await
        }
        Command::Show(ShowCommand::Policy) => setup::policy_show(client, json, stdout).await,
        Command::Show(ShowCommand::Settings) => setup::settings_show(client, json, stdout).await,
        Command::Update(update @ UpdateCommand::Policy { .. }) => {
            setup::policy_update(client, update, json, stdout).await
        }
        Command::Update(UpdateCommand::Settings { request }) => {
            setup::settings_update(client, request, json, stdout).await
        }
        Command::Brief { space_id, owner } => {
            brief::execute(client, space_id, owner, json, stdout).await
        }
        Command::Stats {
            usage,
            space_id,
            since,
        } => setup::stats(client, usage, space_id, since, json, stdout).await,
        _ => Err(not_dispatched()),
    }
}
