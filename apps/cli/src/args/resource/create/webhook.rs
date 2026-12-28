//! `create webhook:<id>` resolution.

use super::CreateArgs;
use crate::args::resource::helpers::{reject, required, validate_webhook_header_name};
use crate::args::{usage, CreateCommand};
use crate::CliError;

impl CreateArgs {
    pub(crate) fn resolve_webhook(self, id: String) -> Result<CreateCommand, CliError> {
        let form = "create webhook:<id>";
        reject(
            form,
            &[
                ("--title", self.title.is_some()),
                ("--prompt", self.prompt.is_some()),
                ("--priority", self.priority.is_some()),
                ("--name", self.name.is_some()),
                ("--file", self.file.is_some()),
                ("--next-trigger-at-ms", self.next_trigger_at_ms.is_some()),
                (
                    "--repeat-every-seconds",
                    self.repeat_every_seconds.is_some(),
                ),
                ("--idempotency-key", self.idempotency_key.is_some()),
                ("--description", self.description.is_some()),
                ("--local", self.local),
            ],
        )?;
        if self.events.is_empty() {
            return Err(usage("`create webhook:<id>` requires --event <name>"));
        }
        let stdin_flags = usize::from(self.secret_stdin)
            + usize::from(self.bearer_token_stdin)
            + usize::from(self.header_stdin.is_some());
        if stdin_flags > 1 {
            return Err(usage(
                        "at most one of --secret-stdin, --bearer-token-stdin, or --header-stdin may be used",
                    ));
        }
        if let Some(name) = &self.header_stdin {
            validate_webhook_header_name(name)?;
        }
        let request = protocol::CreateWebhookRequest {
            id,
            url: required(self.url, form, "--url")?,
            events: self.events,
            space_id: self.space.map(|space| space.as_str().to_owned()),
            task_id: self.task_id.map(|task| task.as_str().to_owned()),
            worker_id: self.worker_id.map(|worker| worker.as_str().to_owned()),
            enabled: !self.disabled,
            secret: None,
            bearer_token: None,
            headers: None,
        };
        Ok(CreateCommand::Webhook {
            request: Box::new(request),
            secret_stdin: self.secret_stdin,
            bearer_token_stdin: self.bearer_token_stdin,
            header_stdin: self.header_stdin,
            test: self.test,
        })
    }
}
