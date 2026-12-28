//! Webhook update flags and `update webhook:<id>` resolution.

use clap::Args;
use protocol::WorkerId;

use super::UpdateArgs;
use crate::args::locator::{canonical_task, canonical_worker};
use crate::args::resource::helpers::{reject, validate_webhook_header_name};
use crate::args::{usage, UpdateCommand};
use crate::CliError;

/// Webhook update flags, flattened into `update webhook:<id>`.
#[derive(Args)]
pub(crate) struct WebhookUpdateArgs {
    /// Webhook destination URL
    #[arg(long, value_name = "URL", help_heading = "Webhook")]
    url: Option<String>,
    /// Webhook event name (repeatable; replaces the events list)
    #[arg(long = "event", value_name = "NAME", help_heading = "Webhook")]
    events: Vec<String>,
    /// Webhook optional Task scope filter
    #[arg(long, value_name = "TASK_ID", value_parser = canonical_task, help_heading = "Webhook")]
    task_id: Option<protocol::TaskId>,
    /// Webhook optional Worker scope filter
    #[arg(long, value_name = "WORKER_ID", value_parser = canonical_worker, help_heading = "Webhook")]
    worker_id: Option<WorkerId>,
    /// Clear the webhook Space scope filter
    #[arg(long, help_heading = "Webhook")]
    clear_space: bool,
    /// Clear the webhook Task scope filter
    #[arg(long, help_heading = "Webhook")]
    clear_task_id: bool,
    /// Clear the webhook Worker scope filter
    #[arg(long, help_heading = "Webhook")]
    clear_worker_id: bool,
    /// Enable the webhook
    #[arg(long, help_heading = "Webhook", conflicts_with = "disabled")]
    enabled: bool,
    /// Disable the webhook
    #[arg(long, help_heading = "Webhook")]
    disabled: bool,
    /// Read a replacement webhook signing secret from standard input
    #[arg(long, help_heading = "Webhook", conflicts_with_all = ["clear_secret", "bearer_token_stdin"])]
    secret_stdin: bool,
    /// Clear the webhook signing secret
    #[arg(long, help_heading = "Webhook")]
    clear_secret: bool,
    /// Read a replacement webhook bearer token from standard input
    #[arg(long, help_heading = "Webhook", conflicts_with = "clear_bearer_token")]
    bearer_token_stdin: bool,
    /// Clear the webhook bearer token
    #[arg(long, help_heading = "Webhook")]
    clear_bearer_token: bool,
    /// Read one custom static webhook header value from standard input
    #[arg(
        long,
        value_name = "NAME",
        help_heading = "Webhook",
        conflicts_with_all = ["clear_header", "clear_headers"]
    )]
    header_stdin: Option<String>,
    /// Clear one custom static webhook header by name (repeatable)
    #[arg(long = "clear-header", value_name = "NAME", help_heading = "Webhook")]
    clear_header: Vec<String>,
    /// Clear every custom static webhook header
    #[arg(long, help_heading = "Webhook", conflicts_with = "clear_header")]
    clear_headers: bool,
}

pub(crate) fn reject_non_webhook_flags(
    form: &str,
    webhook: &WebhookUpdateArgs,
) -> Result<(), CliError> {
    reject(
        form,
        &[
            ("--url", webhook.url.is_some()),
            ("--event", !webhook.events.is_empty()),
            ("--task-id", webhook.task_id.is_some()),
            ("--worker-id", webhook.worker_id.is_some()),
            ("--clear-space", webhook.clear_space),
            ("--clear-task-id", webhook.clear_task_id),
            ("--clear-worker-id", webhook.clear_worker_id),
            ("--enabled", webhook.enabled),
            ("--disabled", webhook.disabled),
            ("--secret-stdin", webhook.secret_stdin),
            ("--clear-secret", webhook.clear_secret),
            ("--bearer-token-stdin", webhook.bearer_token_stdin),
            ("--clear-bearer-token", webhook.clear_bearer_token),
            ("--header-stdin", webhook.header_stdin.is_some()),
            ("--clear-header", !webhook.clear_header.is_empty()),
            ("--clear-headers", webhook.clear_headers),
        ],
    )
}

impl UpdateArgs {
    pub(crate) fn resolve_webhook(self, id: String) -> Result<UpdateCommand, CliError> {
        let webhook = self.webhook;
        if webhook.clear_space && self.task.space.is_some() {
            return Err(usage("--space and --clear-space cannot be combined"));
        }
        if webhook.clear_task_id && webhook.task_id.is_some() {
            return Err(usage("--task-id and --clear-task-id cannot be combined"));
        }
        if webhook.clear_worker_id && webhook.worker_id.is_some() {
            return Err(usage(
                "--worker-id and --clear-worker-id cannot be combined",
            ));
        }
        let stdin_flags = usize::from(webhook.secret_stdin)
            + usize::from(webhook.bearer_token_stdin)
            + usize::from(webhook.header_stdin.is_some());
        if stdin_flags > 1 {
            return Err(usage(
                        "at most one of --secret-stdin, --bearer-token-stdin, or --header-stdin may be used",
                    ));
        }
        if let Some(name) = &webhook.header_stdin {
            validate_webhook_header_name(name)?;
        }
        for name in &webhook.clear_header {
            validate_webhook_header_name(name)?;
        }
        let space_id = if webhook.clear_space {
            Some(None)
        } else {
            self.task
                .space
                .as_ref()
                .map(|space| Some(space.as_str().to_owned()))
        };
        let task_id = if webhook.clear_task_id {
            Some(None)
        } else {
            webhook
                .task_id
                .as_ref()
                .map(|task| Some(task.as_str().to_owned()))
        };
        let worker_id = if webhook.clear_worker_id {
            Some(None)
        } else {
            webhook
                .worker_id
                .as_ref()
                .map(|worker| Some(worker.as_str().to_owned()))
        };
        let enabled = if webhook.enabled {
            Some(true)
        } else if webhook.disabled {
            Some(false)
        } else {
            None
        };
        let events = if webhook.events.is_empty() {
            None
        } else {
            Some(webhook.events.clone())
        };
        let headers = webhook.clear_headers.then_some(None);
        let headers_patch =
            (!webhook.clear_header.is_empty()).then(|| protocol::WebhookHeadersPatch {
                set: std::collections::BTreeMap::new(),
                clear: webhook.clear_header.clone(),
            });
        let request = protocol::UpdateWebhookRequest {
            url: webhook.url.clone(),
            events,
            space_id,
            task_id,
            worker_id,
            enabled,
            secret: webhook.clear_secret.then_some(None),
            bearer_token: webhook.clear_bearer_token.then_some(None),
            headers,
            headers_patch,
        };
        let has_stdin =
            webhook.secret_stdin || webhook.bearer_token_stdin || webhook.header_stdin.is_some();
        if request.is_empty() && !has_stdin {
            return Err(usage(
                "update webhook:<id> requires at least one of --url, --event, --space, \
                         --task-id, --worker-id, --clear-space, --clear-task-id, \
                         --clear-worker-id, --enabled, --disabled, --secret-stdin, \
                         --clear-secret, --bearer-token-stdin, --clear-bearer-token, \
                         --header-stdin, --clear-header, or --clear-headers",
            ));
        }
        Ok(UpdateCommand::Webhook {
            id,
            request: Box::new(request),
            secret_stdin: webhook.secret_stdin,
            bearer_token_stdin: webhook.bearer_token_stdin,
            header_stdin: webhook.header_stdin,
        })
    }
}
