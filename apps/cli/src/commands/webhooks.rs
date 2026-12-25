//! Admin outbound webhook and dynamic MCP Events subscription commands over the Hub API.

use std::collections::BTreeMap;
use std::io::{self, Write};

use client::Client;
use protocol::{CreateWebhookRequest, UpdateWebhookRequest, WebhookRecord};

use super::{render, runtime};
use crate::output;
use crate::CliError;

/// Standard-input sources for webhook secret material.
pub(super) struct WebhookStdin<'a> {
    pub(super) line: Option<&'a str>,
    pub(super) secret: bool,
    pub(super) bearer: bool,
    pub(super) header: Option<&'a str>,
}

/// `webhook test <id>`: send one `webhook.test` event and print its outcome.
pub(super) async fn test<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client.test_webhook(&id).await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::webhook_test(out, &response)
    })
}

/// `list webhook-deliveries`: bounded recent delivery receipts, newest first.
pub(super) async fn list_deliveries<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client.list_webhook_deliveries().await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::webhook_deliveries(out, &response)
    })
}

/// `list webhooks`: merged static and dynamic entries with secrets redacted.
pub(super) async fn list<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client.list_webhooks().await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::webhook_list(out, &response)
    })
}

/// `show webhook:<id>`.
pub(super) async fn show<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let record = client.get_webhook(&id).await.map_err(runtime)?;
    render(stdout, &record, json, |out| {
        output::webhook_record(out, &record)
    })
}

/// `create webhook:<id>`; optional secrets are read from stdin and never printed.
pub(super) async fn create<W: Write>(
    client: &Client,
    mut request: CreateWebhookRequest,
    stdin: WebhookStdin<'_>,
    test: bool,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    if stdin.secret {
        request.secret = Some(read_secret(stdin.line, "webhook secret")?);
    }
    if stdin.bearer {
        request.bearer_token = Some(read_secret(stdin.line, "webhook bearer token")?);
    }
    if let Some(name) = stdin.header {
        let value = read_secret(stdin.line, "webhook header value")?;
        request.headers = Some(BTreeMap::from([(name.to_owned(), value)]));
    }
    let record = client.create_webhook(&request).await.map_err(runtime)?;
    if test {
        let response = client.test_webhook(&record.id).await.map_err(runtime)?;
        let payload = serde_json::json!({ "webhook": &record, "test": &response });
        return render(stdout, &payload, json, |out| {
            output::webhook_record(out, &record)?;
            output::webhook_test(out, &response)
        });
    }
    render_record(stdout, &record, json)
}

/// `update webhook:<id>`; optional secrets are read from stdin and never printed.
pub(super) async fn update<W: Write>(
    client: &Client,
    id: String,
    mut request: UpdateWebhookRequest,
    stdin: WebhookStdin<'_>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    if stdin.secret {
        request.secret = Some(Some(read_secret(stdin.line, "webhook secret")?));
    }
    if stdin.bearer {
        request.bearer_token = Some(Some(read_secret(stdin.line, "webhook bearer token")?));
    }
    if let Some(name) = stdin.header {
        let value = read_secret(stdin.line, "webhook header value")?;
        let set = BTreeMap::from([(name.to_owned(), value.clone())]);
        request.headers = Some(Some(BTreeMap::from([(name.to_owned(), value)])));
        request.headers_patch = Some(protocol::WebhookHeadersPatch {
            set,
            clear: Vec::new(),
        });
    }
    let record = client
        .update_webhook(&id, &request)
        .await
        .map_err(runtime)?;
    render_record(stdout, &record, json)
}

/// `delete webhook:<id>`.
pub(super) async fn delete<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client.delete_webhook(&id).await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::webhook_removed(out, &response)
    })
}

/// `list event-subscriptions`: sanitized dynamic subscriptions.
pub(super) async fn list_event_subscriptions<W: Write>(
    client: &Client,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client.list_event_subscriptions().await.map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::event_subscription_list(out, &response)
    })
}

/// `delete event-subscription:<id>`: revoke one dynamic subscription.
pub(super) async fn delete_event_subscription<W: Write>(
    client: &Client,
    id: String,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let response = client
        .delete_event_subscription(&id)
        .await
        .map_err(runtime)?;
    render(stdout, &response, json, |out| {
        output::event_subscription_removed(out, &response)
    })
}

fn render_record<W: Write>(
    stdout: &mut W,
    record: &WebhookRecord,
    json: bool,
) -> Result<(), CliError> {
    render(stdout, record, json, |out| {
        output::webhook_record(out, record)
    })
}

fn read_secret(stdin_line: Option<&str>, label: &str) -> Result<String, CliError> {
    let raw = match stdin_line {
        Some(line) => line.to_owned(),
        None => {
            let mut line = String::new();
            io::stdin().read_line(&mut line).map_err(|error| {
                CliError::Runtime(format!("failed to read {label} from stdin: {error}"))
            })?;
            line
        }
    };
    let value = raw.trim_end_matches(['\r', '\n']).to_owned();
    if value.is_empty() {
        return Err(CliError::Runtime(format!(
            "no {label} was provided on standard input"
        )));
    }
    Ok(value)
}
