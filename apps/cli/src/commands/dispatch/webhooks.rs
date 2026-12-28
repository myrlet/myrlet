//! Hub dispatch for outbound webhooks and dynamic MCP Events subscriptions.

use std::io::Write;

use client::Client;

use super::super::webhooks;
use super::hub::not_dispatched;
use crate::args::{Command, CreateCommand, DeleteCommand, ListCommand, ShowCommand, UpdateCommand};
use crate::CliError;

pub(super) async fn execute<W: Write>(
    client: &Client,
    command: Command,
    json: bool,
    stdin_line: Option<&str>,
    stdout: &mut W,
) -> Result<(), CliError> {
    match command {
        Command::WebhookTest { id } => webhooks::test(client, id, json, stdout).await,
        Command::List(ListCommand::WebhookDeliveries) => {
            webhooks::list_deliveries(client, json, stdout).await
        }
        Command::List(ListCommand::Webhooks) => webhooks::list(client, json, stdout).await,
        Command::List(ListCommand::EventSubscriptions) => {
            webhooks::list_event_subscriptions(client, json, stdout).await
        }
        Command::Show(ShowCommand::Webhook { id }) => {
            webhooks::show(client, id, json, stdout).await
        }
        Command::Create(CreateCommand::Webhook {
            request,
            secret_stdin,
            bearer_token_stdin,
            header_stdin,
            test,
        }) => {
            webhooks::create(
                client,
                *request,
                webhooks::WebhookStdin {
                    line: stdin_line,
                    secret: secret_stdin,
                    bearer: bearer_token_stdin,
                    header: header_stdin.as_deref(),
                },
                test,
                json,
                stdout,
            )
            .await
        }
        Command::Update(UpdateCommand::Webhook {
            id,
            request,
            secret_stdin,
            bearer_token_stdin,
            header_stdin,
        }) => {
            webhooks::update(
                client,
                id,
                *request,
                webhooks::WebhookStdin {
                    line: stdin_line,
                    secret: secret_stdin,
                    bearer: bearer_token_stdin,
                    header: header_stdin.as_deref(),
                },
                json,
                stdout,
            )
            .await
        }
        Command::Delete(DeleteCommand::Webhook { id }) => {
            webhooks::delete(client, id, json, stdout).await
        }
        Command::Delete(DeleteCommand::EventSubscription { id }) => {
            webhooks::delete_event_subscription(client, id, json, stdout).await
        }
        _ => Err(not_dispatched()),
    }
}
