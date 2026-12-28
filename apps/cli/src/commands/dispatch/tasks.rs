//! Hub dispatch for Task reads, Task management writes, download, and export.

use std::io::Write;

use client::Client;

use super::super::{download, export, tasks as task_commands};
use super::hub::not_dispatched;
use crate::args::{Command, CreateCommand, ListCommand, ShowCommand, UpdateCommand};
use crate::CliError;

pub(super) async fn execute<W: Write>(
    client: &Client,
    command: Command,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        Command::List(ListCommand::Tasks {
            limit,
            status,
            parent_task_id,
            space_id,
            claimed_worker_id,
            owner_worker_id,
            cursor,
        }) => {
            task_commands::list(
                client,
                protocol::TaskListQuery {
                    status,
                    parent_task_id,
                    space_id,
                    claimed_worker_id,
                    owner_worker_id,
                    limit,
                    cursor,
                    ..Default::default()
                },
                json,
                stdout,
            )
            .await
        }
        Command::Show(ShowCommand::Task { id }) => {
            task_commands::show(client, id, json, stdout).await
        }
        Command::Show(ShowCommand::Round { id, number }) => {
            task_commands::show_round(client, id, number, json, stdout).await
        }
        Command::Create(create @ CreateCommand::Task { .. }) => {
            task_commands::create_draft(client, create, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Task { .. }) => {
            task_commands::update(client, update, json, stdout).await
        }
        Command::Download(command) => download::execute(client, command, json, stdout).await,
        Command::Export(command) => export::execute(client, command, json, stdout).await,
        Command::Tasks(command) => task_commands::coordinate(client, command, json, stdout).await,
        _ => Err(not_dispatched()),
    }
}
