//! Executes parsed commands against the Hub client and renders output.
//!
//! Execution-local commands never build a client. A Hub-local Root command is dispatched
//! over `hub/admin.sock` before any HTTP client is created.

use std::fs;
use std::io::{self, Write};

use client::{Client, ClientError};

use crate::args::{
    AnswerCommand, AuthCommand, Command, CreateCommand, DeleteCommand, ListCommand, ShowCommand,
    TasksCommand, UpdateCommand,
};
use crate::CliError;

mod admin;
mod auth;
mod bundle;
mod chat;
mod completions;
mod control_retry;
mod credential;
mod doctor;
mod documents;
mod download;
mod export;
mod inbox;
mod local;
mod mcp;
mod owner;
mod password;
mod prompts;
mod pull;
mod restore;
mod roles;
mod schedules;
mod setup;
mod spaces;
mod tasks;
mod version;
mod watch;
mod webhooks;
mod worker_config;
mod worker_setup;
mod workers;

use credential::{CredentialSource, SelectedCredential};

/// Environment access shared by every command.
pub struct Env<'a> {
    pub hub_url: &'a str,
    pub hub_ca_file: Option<&'a str>,
    pub admin_token: Option<&'a str>,
    pub home: Option<&'a str>,
    pub credential_mode: Option<&'a str>,
}

impl Env<'_> {
    /// The credential-selection view of this environment.
    pub(super) fn source(&self) -> CredentialSource<'_> {
        CredentialSource {
            hub_url: self.hub_url,
            admin_token: self.admin_token,
            home: self.home,
            credential_mode: self.credential_mode,
        }
    }
}

/// Execute one command, writing structured output to `stdout`.
///
/// `stderr` carries human progress and diagnostics. Under `--json`, most commands write a
/// single JSON result object to `stdout` (and a structured error object to `stderr` on
/// failure); `watch` streams NDJSON lines instead.
pub async fn execute<W: Write, E: Write>(
    env: &Env<'_>,
    command: Command,
    json: bool,
    stdout: &mut W,
    stderr: &mut E,
) -> Result<(), CliError> {
    execute_with_stdin(env, command, json, None, stdout, stderr).await
}

/// Execute one command with an optional injected standard-input line (tests only; the
/// binary always passes `None` and reads the process stdin).
pub async fn execute_with_stdin<W: Write, E: Write>(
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
    match command {
        Command::Help(_) => Ok(()),
        Command::Version => version::execute(json, stdout),
        Command::McpConfig { client } => mcp::config(env, client, stdout),
        Command::Doctor => doctor::execute(env, json, stdout).await,
        Command::Completions(shell) => completions::execute(shell, json, stdout),
        Command::CheckConfig => worker_setup::check_config(env, json, stdout),
        Command::Show(ShowCommand::WorkerConfig) => worker_config::show(env, json, stdout),
        Command::Update(UpdateCommand::WorkerConfig(update)) => {
            worker_config::update(env, update, json, stdout)
        }
        Command::Pair { hub_url, worker_id } => {
            worker_setup::pair(env, hub_url, worker_id, json, stdout, stderr).await
        }
        Command::ImportWorker { file, stdin } => {
            worker_setup::import(env, file, stdin, json, stdout)
        }
        Command::Local(command) => local::execute(env, command, json, stdout).await,
        Command::Claim {
            task_id,
            slot_id,
            capabilities,
            executor_kind,
        } => {
            pull::run_claim(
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
            pull::run_settle(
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
            pull::run_settle(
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
            pull::run_settle(env, task_id, pull::SettleOutcome::Idle, None, json, stdout).await
        }
        Command::Restore {
            input,
            target,
            force,
        } => restore::execute(input, target, force, json, stdout).await,
        Command::Auth(command) => match command {
            AuthCommand::Login { .. } | AuthCommand::Logout | AuthCommand::Whoami => {
                auth::execute(env, command, json, stdin_line, stdout, stderr).await
            }
            other => admin::execute(env, other, json, stdout).await,
        },
        Command::List(ListCommand::Credentials { local: false }) => {
            admin::credentials_list(env, json, stdout).await
        }
        Command::Create(CreateCommand::Credential {
            tier,
            label,
            local: false,
        }) => admin::create_credential(env, tier, label, json, stdout).await,
        Command::Tasks(TasksCommand::Import {
            file,
            variables,
            dry_run: true,
            ..
        }) => bundle::dry_run(file, variables, json, stdout),
        operation => {
            let client = authorize(env, operation.requires_admin()).await?;
            run_hub(&client, operation, json, stdin_line, stdout, stderr).await
        }
    }
}

/// Dispatch a Hub-backed operation over an authorized client.
async fn run_hub<W: Write, E: Write>(
    client: &Client,
    command: Command,
    json: bool,
    stdin_line: Option<&str>,
    stdout: &mut W,
    stderr: &mut E,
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
            tasks::list(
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
        Command::OwnerBrief { inbox_cursor } => {
            owner::brief(client, inbox_cursor.as_deref(), json, stdout).await
        }
        Command::WebhookTest { id } => webhooks::test(client, id, json, stdout).await,
        Command::Answer(AnswerCommand {
            id,
            request,
            idempotency_key,
        }) => {
            let key = idempotency_key.unwrap_or_else(new_key);
            let message = client
                .answer_message(&key, &id, &request)
                .await
                .map_err(|err| runtime_idempotent(err, &key))?;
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
                .map_err(|err| runtime_idempotent(err, &key))?;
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
                .map_err(|err| runtime_idempotent(err, &key))?;
            inbox::message(client, stdout, &message, json).await
        }
        Command::List(ListCommand::Workers) => workers::list(client, json, stdout).await,
        Command::List(ListCommand::Spaces) => spaces::list(client, json, stdout).await,
        Command::List(ListCommand::Prompts) => prompts::list(client, json, stdout).await,
        Command::List(ListCommand::Roles) => roles::list(client, json, stdout).await,
        Command::List(ListCommand::Capabilities) => {
            setup::capabilities_list(client, json, stdout).await
        }
        Command::List(ListCommand::Schedules) => schedules::list(client, json, stdout).await,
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
        Command::Show(ShowCommand::Schedule { id }) => {
            schedules::show(client, id, json, stdout).await
        }
        Command::Create(create @ CreateCommand::Schedule { .. }) => {
            schedules::create(client, create, json, stdout).await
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
        Command::Update(update @ UpdateCommand::Schedule { .. }) => {
            schedules::update(client, update, json, stdout).await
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
        Command::Delete(DeleteCommand::Schedule {
            id,
            idempotency_key,
        }) => schedules::delete(client, id, idempotency_key, json, stdout).await,
        Command::Show(ShowCommand::Task { id }) => tasks::show(client, id, json, stdout).await,
        Command::Show(ShowCommand::Round { id, number }) => {
            tasks::show_round(client, id, number, json, stdout).await
        }
        Command::Download(command) => download::execute(client, command, json, stdout).await,
        Command::Export(command) => export::execute(client, command, json, stdout).await,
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
        Command::Show(ShowCommand::Policy) => setup::policy_show(client, json, stdout).await,
        Command::Show(ShowCommand::Settings) => setup::settings_show(client, json, stdout).await,
        Command::Create(CreateCommand::Space { id, name }) => {
            spaces::create(client, id, name, json, stdout).await
        }
        Command::Create(create @ CreateCommand::Role { .. }) => {
            roles::create(client, create, json, stdout).await
        }
        Command::Create(create @ CreateCommand::Task { .. }) => {
            tasks::create_draft(client, create, json, stdout).await
        }
        Command::Create(CreateCommand::Capability { name, description }) => {
            setup::capability_create(client, name, description, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Role { .. }) => {
            roles::update(client, update, json, stdout).await
        }
        Command::Update(update @ UpdateCommand::Task { .. }) => {
            tasks::update(client, update, json, stdout).await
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
        Command::Update(update @ UpdateCommand::Policy { .. }) => {
            setup::policy_update(client, update, json, stdout).await
        }
        Command::Update(UpdateCommand::Settings { request }) => {
            setup::settings_update(client, request, json, stdout).await
        }
        Command::Delete(DeleteCommand::Space { id }) => {
            spaces::delete(client, id, json, stdout).await
        }
        Command::Delete(DeleteCommand::Webhook { id }) => {
            webhooks::delete(client, id, json, stdout).await
        }
        Command::Delete(DeleteCommand::EventSubscription { id }) => {
            webhooks::delete_event_subscription(client, id, json, stdout).await
        }
        Command::Delete(DeleteCommand::Role { name }) => {
            roles::delete(client, DeleteCommand::Role { name }, json, stdout).await
        }
        Command::Delete(DeleteCommand::Prompt { id }) => {
            prompts::delete(client, id, json, stdout).await
        }
        Command::Delete(DeleteCommand::Capability { name }) => {
            setup::capability_delete(client, name, json, stdout).await
        }
        Command::Tasks(command) => tasks::coordinate(client, command, json, stdout).await,
        Command::Stats {
            usage,
            space_id,
            since,
        } => setup::stats(client, usage, space_id, since, json, stdout).await,
        Command::Watch {
            limit,
            targets,
            until_idle,
            until_settled,
            until_inbox,
            until_any,
            until_attention,
            space,
            inbox_after,
            after_event,
            epoch,
            round,
            timeout_seconds,
        } => {
            watch::watch(
                client,
                watch::Request {
                    limit,
                    targets,
                    until_idle,
                    until_settled,
                    until_inbox,
                    until_any,
                    until_attention,
                    space,
                    inbox_after,
                    after_event,
                    epoch,
                    round,
                    timeout_seconds,
                },
                json,
                stdout,
                stderr,
            )
            .await
        }
        _ => Err(CliError::Runtime(
            "internal error: command was not dispatched over the Hub".into(),
        )),
    }
}

/// Select the credential a command presents and build the native client.
///
/// An Admin command never falls back to a Worker credential; a Worker or Owner command uses
/// the selected Admin credential when present, else its Worker credential. The CLI never
/// inspects or selects a permission tier; the Hub decides.
async fn authorize(env: &Env<'_>, requires_admin: bool) -> Result<Client, CliError> {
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
pub(super) async fn authorize_admin(env: &Env<'_>) -> Result<client::HubAdmin, CliError> {
    let credential = credential::select(&env.source(), true).await?;
    let SelectedCredential::Admin { token, origin, .. } = credential else {
        return Err(CliError::Usage(
            "this command requires an Admin credential".to_string(),
        ));
    };
    client::HubAdmin::new(&origin, token, env.hub_ca_file.map(std::path::Path::new))
        .map_err(runtime)
}

pub(super) fn new_key() -> String {
    format!("myrlet-{}", uuid::Uuid::new_v4().simple())
}

/// Parse one canonical Task ID at a CLI command boundary before any Hub call.
pub(super) fn parse_task_id(raw: &str) -> Result<protocol::TaskId, CliError> {
    protocol::TaskId::new(raw).map_err(|_| {
        CliError::Usage(format!(
            "a Task ID must be 16 Crockford Base32 characters, got {raw:?}"
        ))
    })
}

/// Parse one canonical Worker ID at a CLI command boundary before any Hub call.
pub(super) fn parse_worker_id(raw: &str) -> Result<protocol::WorkerId, CliError> {
    protocol::WorkerId::new(raw).map_err(|_| {
        CliError::Usage(format!(
            "a Worker ID must be 16 Crockford Base32 characters, got {raw:?}"
        ))
    })
}

/// Parse one canonical Schedule ID at a CLI command boundary before any Hub call.
pub(super) fn parse_schedule_id(raw: &str) -> Result<protocol::ScheduleId, CliError> {
    protocol::ScheduleId::new(raw).map_err(|_| {
        CliError::Usage(format!(
            "a Schedule ID must be 16 Crockford Base32 characters, got {raw:?}"
        ))
    })
}

pub(super) fn runtime(error: ClientError) -> CliError {
    CliError::Runtime(client_error_message(&error))
}

/// Render one client failure, appending the Hub's structured remediation fields.
pub(super) fn client_error_message(error: &ClientError) -> String {
    match error {
        ClientError::Unauthorized(Some(detail)) => {
            let mut message = format!("Hub rejected the bearer credential: {}", detail.message);
            if let Some(hint) = &detail.hint {
                message.push_str(&format!(
                    "\nhint: {}",
                    crate::output::sanitize_terminal(hint)
                ));
            }
            message
        }
        ClientError::Http { .. } => {
            let mut message = error.to_string();
            if let Some(detail) = error.http_detail() {
                for (label, value) in [
                    ("hint", &detail.hint),
                    ("field", &detail.field),
                    ("param", &detail.param),
                    ("requestId", &detail.request_id),
                ] {
                    if let Some(value) = value {
                        message.push_str(&format!(
                            "\n{label}: {}",
                            crate::output::sanitize_terminal(value)
                        ));
                    }
                }
            }
            message
        }
        other => other.to_string(),
    }
}

/// Map a submit/retry/import failure whose outcome may be unknown.
///
/// Re-running such a request can create a duplicate Task, so the exact key used is always
/// reported for the operator to retry with. Ambiguous outcomes are transport failures, an
/// undecodable success response, request timeouts, rate limits, and server-side failures; a
/// definitive rejection (4xx) needs no hint. No automatic retry happens here.
pub(super) fn runtime_idempotent(error: ClientError, key: &str) -> CliError {
    if error_may_have_committed(&error) {
        CliError::Runtime(format!(
            "{}\nthe outcome is uncertain; retry with --idempotency-key {key}",
            client_error_message(&error)
        ))
    } else {
        CliError::Runtime(client_error_message(&error))
    }
}

fn error_may_have_committed(error: &ClientError) -> bool {
    match error {
        ClientError::Transport(_) | ClientError::Decode(_) => true,
        ClientError::Http { status, .. } => matches!(*status, 408 | 429) || *status >= 500,
        ClientError::InvalidUrl(_)
        | ClientError::InvalidArgument(_)
        | ClientError::Unauthorized(_)
        | ClientError::Write(_)
        | ClientError::StreamOverflow => false,
    }
}

/// Render either the serialized JSON value or the domain's human text.
pub(super) fn render<W: Write, T: serde::Serialize>(
    out: &mut W,
    value: &T,
    json: bool,
    text: impl FnOnce(&mut W) -> io::Result<()>,
) -> Result<(), CliError> {
    let result = if json {
        crate::output::to_json(out, value)
    } else {
        text(out)
    };
    result.map_err(|error| CliError::Runtime(error.to_string()))
}

pub(super) fn render_result(result: io::Result<()>) -> Result<(), CliError> {
    result.map_err(|error| CliError::Runtime(error.to_string()))
}

pub(super) fn read_json<T: serde::de::DeserializeOwned>(path: &str) -> Result<T, CliError> {
    let text = fs::read_to_string(path)
        .map_err(|error| CliError::Runtime(format!("failed to read {path}: {error}")))?;
    serde_json::from_str(&text)
        .map_err(|error| CliError::Runtime(format!("failed to decode {path}: {error}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(error: ClientError) -> String {
        match runtime_idempotent(error, "fixed-key-1") {
            CliError::Runtime(message) => message,
            CliError::Usage(message) => panic!("unexpected usage error: {message}"),
            CliError::Timeout => panic!("unexpected timeout"),
        }
    }

    #[test]
    fn only_ambiguous_outcomes_keep_the_idempotency_key_hint() {
        fn http(status: u16, code: &str, message: &str) -> ClientError {
            ClientError::Http {
                status,
                code: code.to_string(),
                message: message.to_string(),
                detail: None,
            }
        }

        let ambiguous = [
            ClientError::Transport("connection reset".to_string()),
            ClientError::Decode("bad response body".to_string()),
            http(408, "RequestTimeout", "timed out"),
            http(429, "TooManyRequests", "slow down"),
            http(503, "Unavailable", "draining"),
        ];
        for error in ambiguous {
            let message = message(error);
            assert!(
                message.contains("retry with --idempotency-key fixed-key-1"),
                "{message}"
            );
        }

        for status in [400, 403, 404, 409, 413] {
            let message = message(http(status, "Rejected", "rejected"));
            assert!(!message.contains("--idempotency-key"), "{message}");
        }
    }

    #[test]
    fn a_structured_http_error_appends_its_remediation_and_request_id() {
        let error = ClientError::Http {
            status: 400,
            code: "InvalidInput".to_string(),
            message: "the reason is too long".to_string(),
            detail: Some(Box::new(client::HttpDetail {
                hint: Some("keep it under 2000 characters".into()),
                field: Some("reason".into()),
                param: Some("reason".into()),
                request_id: Some("req_9".into()),
                current_tier: None,
            })),
        };
        let rendered = client_error_message(&error);
        assert!(
            rendered.contains("hint: keep it under 2000 characters"),
            "{rendered}"
        );
        assert!(rendered.contains("field: reason"), "{rendered}");
        assert!(rendered.contains("param: reason"), "{rendered}");
        assert!(rendered.contains("requestId: req_9"), "{rendered}");
    }
}
