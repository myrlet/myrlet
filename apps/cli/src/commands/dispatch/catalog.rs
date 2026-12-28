//! Hub dispatch for Workers, Spaces, Prompts, Roles, and coordinator Documents.

use std::io::Write;

use client::Client;

use super::super::{documents, prompts, roles, spaces, workers};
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
        Command::List(ListCommand::Workers) => workers::list(client, json, stdout).await,
        Command::List(ListCommand::Spaces) => spaces::list(client, json, stdout).await,
        Command::List(ListCommand::Prompts) => prompts::list(client, json, stdout).await,
        Command::List(ListCommand::Roles) => roles::list(client, json, stdout).await,
        Command::Show(ShowCommand::Worker { id }) => workers::show(client, id, json, stdout).await,
        Command::Show(ShowCommand::Space { id }) => spaces::show(client, id, json, stdout).await,
        Command::Show(ShowCommand::SpaceGrants { id }) => {
            spaces::show_grants(client, id, json, stdout).await
        }
        Command::Show(ShowCommand::Prompt { id }) => prompts::show(client, id, json, stdout).await,
        Command::Show(ShowCommand::Document {
            id,
            revisions,
            revision,
        }) => documents::show(client, id, revisions, revision, json, stdout).await,
        Command::Show(ShowCommand::Role { name }) => roles::show(client, name, json, stdout).await,
        Command::Create(CreateCommand::Space { id, name }) => {
            spaces::create(client, id, name, json, stdout).await
        }
        Command::Create(create @ CreateCommand::Role { .. }) => {
            roles::create(client, create, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Role { .. }) => {
            roles::update(client, update, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Worker { .. }) => {
            workers::update(client, update, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Space { .. }) => {
            spaces::update(client, update, json, stdout).await
        }
        Command::Update(UpdateCommand::SpaceGrant {
            id,
            worker_id,
            level,
        }) => spaces::grant(client, id, worker_id, level, json, stdout).await,
        Command::Update(UpdateCommand::SpaceRevoke { id, worker_id }) => {
            spaces::revoke(client, id, worker_id, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Prompt { .. }) => {
            prompts::update(client, update, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Document { .. }) => {
            documents::update(client, update, json, stdout).await
        }
        Command::Delete(DeleteCommand::Space { id }) => {
            spaces::delete(client, id, json, stdout).await
        }
        Command::Delete(DeleteCommand::Role { name }) => {
            roles::delete(client, DeleteCommand::Role { name }, json, stdout).await
        }
        Command::Delete(DeleteCommand::Prompt { id }) => {
            prompts::delete(client, id, json, stdout).await
        }
        _ => Err(not_dispatched()),
    }
}
