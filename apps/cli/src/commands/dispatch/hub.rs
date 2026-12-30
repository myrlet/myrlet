//! Routes Hub-backed commands to the command domain that executes them.

use std::io::Write;

use client::Client;

use super::super::watch;
use super::{catalog, inbox, schedules, setup, tasks, webhooks};
use crate::args::{Command, CreateCommand, DeleteCommand, ListCommand, ShowCommand, UpdateCommand};
use crate::CliError;

/// The command domain that owns one Hub-backed operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Domain {
    Tasks,
    Inbox,
    Catalog,
    Schedules,
    Setup,
    Webhooks,
    Watch,
}

fn domain(command: &Command) -> Option<Domain> {
    match command {
        Command::List(ListCommand::Tasks { .. })
        | Command::Show(ShowCommand::Task { .. })
        | Command::Show(ShowCommand::Round { .. })
        | Command::Create(CreateCommand::Task { .. })
        | Command::Update(UpdateCommand::Task { .. })
        | Command::Download(_)
        | Command::Export(_)
        | Command::Tasks(_) => Some(Domain::Tasks),

        Command::List(ListCommand::Messages { .. })
        | Command::Answer(_)
        | Command::Show(ShowCommand::Message { .. })
        | Command::Create(CreateCommand::Message { .. })
        | Command::Update(UpdateCommand::Message { .. })
        | Command::Chat(_)
        | Command::OwnerBrief { .. } => Some(Domain::Inbox),

        Command::List(
            ListCommand::Workers | ListCommand::Spaces | ListCommand::Prompts | ListCommand::Roles,
        )
        | Command::Show(
            ShowCommand::Worker { .. }
            | ShowCommand::Space { .. }
            | ShowCommand::SpaceGrants { .. }
            | ShowCommand::Prompt { .. }
            | ShowCommand::Document { .. }
            | ShowCommand::Role { .. },
        )
        | Command::Create(CreateCommand::Role { .. } | CreateCommand::Space { .. })
        | Command::Update(
            UpdateCommand::Role { .. }
            | UpdateCommand::Worker { .. }
            | UpdateCommand::Space { .. }
            | UpdateCommand::SpaceGrant { .. }
            | UpdateCommand::SpaceRevoke { .. }
            | UpdateCommand::Prompt { .. }
            | UpdateCommand::Document { .. },
        )
        | Command::Delete(
            DeleteCommand::Space { .. } | DeleteCommand::Prompt { .. } | DeleteCommand::Role { .. },
        ) => Some(Domain::Catalog),

        Command::List(ListCommand::Schedules)
        | Command::Show(ShowCommand::Schedule { .. })
        | Command::Create(CreateCommand::Schedule { .. })
        | Command::Update(UpdateCommand::Schedule { .. })
        | Command::Delete(DeleteCommand::Schedule { .. }) => Some(Domain::Schedules),

        Command::List(ListCommand::Capabilities)
        | Command::Create(CreateCommand::Capability { .. })
        | Command::Delete(DeleteCommand::Capability { .. })
        | Command::Show(ShowCommand::Policy)
        | Command::Show(ShowCommand::Settings)
        | Command::Update(UpdateCommand::Policy { .. })
        | Command::Update(UpdateCommand::Settings { .. })
        | Command::Brief { .. }
        | Command::Stats { .. } => Some(Domain::Setup),

        Command::WebhookTest { .. }
        | Command::List(
            ListCommand::Webhooks
            | ListCommand::WebhookDeliveries
            | ListCommand::EventSubscriptions,
        )
        | Command::Show(ShowCommand::Webhook { .. })
        | Command::Create(CreateCommand::Webhook { .. })
        | Command::Update(UpdateCommand::Webhook { .. })
        | Command::Delete(
            DeleteCommand::Webhook { .. } | DeleteCommand::EventSubscription { .. },
        ) => Some(Domain::Webhooks),

        Command::Watch { .. } => Some(Domain::Watch),
        _ => None,
    }
}

/// Dispatch one authorized Hub-backed command to its domain.
pub(super) async fn execute<W: Write, E: Write>(
    client: &Client,
    command: Command,
    json: bool,
    stdin_line: Option<&str>,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    let Some(domain) = domain(&command) else {
        return Err(not_dispatched());
    };
    match domain {
        Domain::Tasks => tasks::execute(client, command, json, stdout).await,
        Domain::Inbox => inbox::execute(client, command, json, stdout).await,
        Domain::Catalog => catalog::execute(client, command, json, stdout).await,
        Domain::Schedules => schedules::execute(client, command, json, stdout).await,
        Domain::Setup => setup::execute(client, command, json, stdout).await,
        Domain::Webhooks => webhooks::execute(client, command, json, stdin_line, stdout).await,
        Domain::Watch => watch::watch(client, command, json, stdout, stderr).await,
    }
}

pub(super) fn not_dispatched() -> CliError {
    CliError::Runtime("internal error: command was not dispatched over the Hub".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::TasksCommand;

    #[test]
    fn routes_hub_commands_and_leaves_local_commands_unrouted() {
        assert_eq!(
            domain(&Command::Show(ShowCommand::Policy)),
            Some(Domain::Setup)
        );
        assert_eq!(
            domain(&Command::List(ListCommand::Webhooks)),
            Some(Domain::Webhooks)
        );
        assert_eq!(
            domain(&Command::Tasks(TasksCommand::Eligibility {
                id: "R1DX502S605EFK24".into()
            })),
            Some(Domain::Tasks)
        );
        assert_eq!(domain(&Command::Show(ShowCommand::WorkerConfig)), None);
        assert_eq!(domain(&Command::Version), None);
    }
}
