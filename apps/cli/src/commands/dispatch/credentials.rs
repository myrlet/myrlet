//! Credential selection and native Hub client construction for Hub-backed commands.

use client::Client;

use super::super::credential::{self, SelectedCredential};
use super::super::Env;
use super::errors::runtime;
use crate::args::{Command, ShowCommand};
use crate::CliError;

/// Whether a command must present an Admin credential and never fall back to a Worker.
///
/// `Command::requires_admin` classifies the Admin-only command families. `show policy`
/// reads the Admin-only `GET /v1/settings/security-trust` route and its CLI reference
/// credential is Admin, so dispatch refuses a Worker credential for it locally instead of
/// sending the request for the Hub to reject.
pub(super) fn requires_admin(command: &Command) -> bool {
    command.requires_admin() || matches!(command, Command::Show(ShowCommand::Policy))
}

/// Select the credential a command presents and build the native client.
///
/// An Admin command never falls back to a Worker credential; a Worker or Owner command uses
/// the selected Admin credential when present, else its Worker credential. The CLI never
/// inspects or selects a permission tier; the Hub decides.
pub(crate) async fn authorize(env: &Env<'_>, requires_admin: bool) -> Result<Client, CliError> {
    let selected = credential::select(&env.source(), requires_admin).await?;
    let token = match &selected {
        SelectedCredential::Admin { token, .. } | SelectedCredential::Worker { token } => {
            token.clone()
        }
    };
    let base_url = match &selected {
        SelectedCredential::Admin { origin, .. } => origin.clone(),
        SelectedCredential::Worker { .. } => env.hub_url.to_string(),
    };
    Client::new_with_ca(&base_url, token, env.hub_ca_file.map(std::path::Path::new))
        .map_err(runtime)
}

/// Build an Admin-authenticated `HubAdmin`, verifying Hub binding first.
pub(crate) async fn authorize_admin(env: &Env<'_>) -> Result<client::HubAdmin, CliError> {
    let credential = credential::select(&env.source(), true).await?;
    let SelectedCredential::Admin { token, origin, .. } = credential else {
        return Err(CliError::Usage(
            "this command requires an Admin credential".to_string(),
        ));
    };
    client::HubAdmin::new(&origin, token, env.hub_ca_file.map(std::path::Path::new))
        .map_err(runtime)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::args::{ListCommand, UpdateCommand};

    #[test]
    fn show_policy_is_an_admin_command_like_show_settings() {
        assert!(requires_admin(&Command::Show(ShowCommand::Policy)));
        assert!(requires_admin(&Command::Show(ShowCommand::Settings)));
        assert!(requires_admin(&Command::WebhookTest {
            id: "ops-alerts".into()
        }));
    }

    #[test]
    fn ordinary_reads_and_withdrawals_do_not_require_an_admin_credential() {
        let list_tasks = Command::List(ListCommand::Tasks {
            limit: None,
            status: None,
            parent_task_id: None,
            space_id: None,
            claimed_worker_id: None,
            owner_worker_id: None,
            cursor: None,
        });
        assert!(!requires_admin(&list_tasks));
        assert!(!requires_admin(&Command::Show(ShowCommand::Task {
            id: "R1DX502S605EFK24".into()
        })));
        assert!(!requires_admin(&Command::Update(UpdateCommand::Message {
            id: "msg_0123456789abcdef0123456789abcdef".into(),
            request: protocol::UpdateMessageRequest::Withdraw(true),
            idempotency_key: None,
        })));
        assert!(requires_admin(&Command::Update(UpdateCommand::Message {
            id: "msg_0123456789abcdef0123456789abcdef".into(),
            request: protocol::UpdateMessageRequest::Read(true),
            idempotency_key: None,
        })));
    }
}
