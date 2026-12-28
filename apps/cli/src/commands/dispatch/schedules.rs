//! Hub dispatch for standalone Schedule commands.

use std::io::Write;

use client::Client;

use super::super::schedules;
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
        Command::List(ListCommand::Schedules) => schedules::list(client, json, stdout).await,
        Command::Show(ShowCommand::Schedule { id }) => {
            schedules::show(client, id, json, stdout).await
        }
        Command::Create(create @ CreateCommand::Schedule { .. }) => {
            schedules::create(client, create, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Schedule { .. }) => {
            schedules::update(client, update, json, stdout).await
        }
        Command::Delete(DeleteCommand::Schedule {
            id,
            idempotency_key,
        }) => schedules::delete(client, id, idempotency_key, json, stdout).await,
        _ => Err(not_dispatched()),
    }
}
