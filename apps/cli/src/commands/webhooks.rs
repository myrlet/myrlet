//! Outbound webhook administration: explicit connectivity test and recent delivery
//! receipts over the Hub API.

use std::io::Write;

use client::Client;

use super::{render, runtime};
use crate::output;
use crate::CliError;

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
