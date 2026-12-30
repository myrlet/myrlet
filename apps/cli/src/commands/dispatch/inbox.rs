//! Hub dispatch for Inbox messages, Space Chat, and the Owner brief.

use std::io::Write;

use client::Client;

use super::super::{chat, inbox, owner};
use super::errors::{runtime, runtime_idempotent};
use super::hub::not_dispatched;
use super::ids::new_key;
use crate::args::{AnswerCommand, Command, CreateCommand, ListCommand, ShowCommand, UpdateCommand};
use crate::CliError;

pub(super) async fn execute<W: Write>(
    client: &Client,
    command: Command,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        Command::List(ListCommand::Messages {
            limit,
            cursor,
            summary,
        }) => {
            if summary {
                inbox::summary(client, limit, cursor, json, stdout).await
            } else {
                inbox::list(client, limit, cursor, json, stdout).await
            }
        }
        Command::Chat(command) => chat::execute(client, command, json, stdout).await,
        Command::OwnerBrief {
            inbox_cursor,
            mentions_cursor,
        } => {
            owner::brief(
                client,
                inbox_cursor.as_deref(),
                mentions_cursor.as_deref(),
                json,
                stdout,
            )
            .await
        }
        Command::Answer(AnswerCommand {
            id,
            request,
            idempotency_key,
        }) => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let message = client
                .answer_message(&key, &id, &request)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            inbox::message(client, stdout, &message, json).await
        }
        Command::Show(ShowCommand::Message { id }) => {
            let message = client.get_message(&id).await.map_err(runtime)?;
            inbox::message(client, stdout, &message, json).await
        }
        Command::Create(CreateCommand::Message {
            request,
            idempotency_key,
        }) => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let message = client
                .create_message(&key, &request)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            inbox::message(client, stdout, &message, json).await
        }
        Command::Update(UpdateCommand::Message {
            id,
            request,
            idempotency_key,
        }) => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let message = client
                .update_message(&key, &id, &request)
                .await
                .map_err(|error| runtime_idempotent(error, &key))?;
            inbox::message(client, stdout, &message, json).await
        }
        _ => Err(not_dispatched()),
    }
}
