//! Command dispatch grouped by command domain.
//!
//! Execution-local, offline, pull, and Hub-local Root commands are dispatched here without
//! building a Hub client. Every other command selects a credential, builds the shared Hub
//! client, and is routed to its domain in [`hub`].

mod catalog;
mod credentials;
mod errors;
mod hub;
mod ids;
mod inbox;
mod render;
mod schedules;
mod setup;
mod tasks;
mod webhooks;

#[cfg(test)]
mod tests;

pub(crate) use credentials::{authorize, authorize_admin};
pub(crate) use errors::{client_error_message, runtime, runtime_idempotent};
pub(crate) use ids::{new_key, parse_schedule_id, parse_task_id, parse_worker_id};
pub(crate) use render::{read_json, render, render_result};

use std::io::Write;

use crate::args::{
    AuthCommand, Command, CreateCommand, ListCommand, ShowCommand, TasksCommand, UpdateCommand,
};
use crate::CliError;

use super::{
    admin, auth, bundle, completions, doctor, local, mcp, pull, restore, version, worker_config,
    worker_setup, Env,
};

/// Execute one parsed command, routing local commands directly and Hub-backed commands
/// through credential selection and the domain dispatcher.
pub(super) async fn execute<W: Write, E: Write>(
    env: &Env<'_>,
    command: Command,
    json: bool,
    stdin_line: Option<&str>,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    if matches!(command, Command::Mcp) {
        return match stdin_line {
            Some(text) => {
                let reader =
                    tokio::io::BufReader::new(std::io::Cursor::new(text.as_bytes().to_vec()));
                mcp::serve(reader, env, stdout, stderr).await
            }
            None => {
                let reader = tokio::io::BufReader::new(tokio::io::stdin());
                mcp::serve(reader, env, stdout, stderr).await
            }
        };
    }
    if let Some(create_only) = command.web_password() {
        return auth::run_web_password(env, create_only, json, stdout);
    }
    if let Some(local) = command.local_admin() {
        return auth::run_local_admin(env, local, json, stdout);
    }
    let operation = match command {
        Command::Help(_) => return Ok(()),
        Command::Version => return version::execute(json, stdout),
        Command::McpConfig { client } => return mcp::config(env, client, json, stdout),
        Command::Doctor => return doctor::execute(env, json, stdout).await,
        Command::Completions(shell) => return completions::execute(shell, json, stdout),
        Command::CheckConfig => return worker_setup::check_config(env, json, stdout),
        Command::Show(ShowCommand::WorkerConfig) => return worker_config::show(env, json, stdout),
        Command::Update(UpdateCommand::WorkerConfig(update)) => {
            return worker_config::update(env, update, json, stdout)
        }
        Command::Pair { hub_url, worker_id } => {
            return worker_setup::pair(env, hub_url, worker_id, json, stdout, stderr).await
        }
        Command::ImportWorker { file, stdin } => {
            return worker_setup::import(env, file, stdin, json, stdout)
        }
        Command::Local(command) => return local::execute(env, command, json, stdout).await,
        Command::Claim {
            task_id,
            slot_id,
            capabilities,
            executor_kind,
        } => {
            return pull::run_claim(
                env,
                protocol::ClaimRequest {
                    task_id,
                    slot_id,
                    executor_kind,
                    capabilities,
                },
                json,
                stdout,
            )
            .await
        }
        Command::Finish { task_id } => {
            return pull::run_settle(
                env,
                task_id,
                pull::SettleOutcome::Finished,
                None,
                json,
                stdout,
            )
            .await
        }
        Command::Fail {
            task_id,
            diagnostic,
        } => {
            return pull::run_settle(
                env,
                task_id,
                pull::SettleOutcome::Failed { diagnostic },
                None,
                json,
                stdout,
            )
            .await
        }
        Command::Settle { task_id, .. } => {
            return pull::run_settle(env, task_id, pull::SettleOutcome::Idle, None, json, stdout)
                .await
        }
        Command::Restore {
            input,
            target,
            force,
        } => return restore::execute(input, target, force, json, stdout).await,
        Command::Auth(command) => {
            return match command {
                AuthCommand::Login { .. } | AuthCommand::Logout | AuthCommand::Whoami => {
                    auth::execute(env, command, json, stdin_line, stdout, stderr).await
                }
                other => admin::execute(env, other, json, stdout).await,
            }
        }
        Command::List(ListCommand::Credentials { local: false }) => {
            return admin::credentials_list(env, json, stdout).await
        }
        Command::Create(CreateCommand::Credential {
            tier,
            label,
            local: false,
        }) => return admin::create_credential(env, tier, label, json, stdout).await,
        Command::Tasks(TasksCommand::Import {
            file,
            variables,
            dry_run: true,
            ..
        }) => return bundle::dry_run(file, variables, json, stdout),
        operation => operation,
    };
    let requires_admin = credentials::requires_admin(&operation);
    let client = credentials::authorize(env, requires_admin).await?;
    hub::execute(&client, operation, json, stdin_line, stdout, stderr).await
}
