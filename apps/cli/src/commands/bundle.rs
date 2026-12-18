//! Task Bundle import and offline dry-run execution.

use std::collections::BTreeMap;
use std::io::Write;

use client::Client;
use serde::Serialize;
use serde_json::Value;

use super::{new_key, render, runtime_idempotent};
use crate::bundle::prepare_bundle;
use crate::output;
use crate::CliError;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct DryRunReport {
    dry_run: bool,
    valid: bool,
    task_count: usize,
    tasks: Vec<Value>,
}

/// Validate and explain one Bundle locally without selecting credentials or building a client.
pub(super) fn dry_run<W: Write>(
    file: String,
    variables: BTreeMap<String, String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let request = prepare_bundle(&file, &variables)?;
    let report = DryRunReport {
        dry_run: true,
        valid: true,
        task_count: request.tasks.len(),
        tasks: request
            .tasks
            .iter()
            .map(protocol::TaskDefinition::submission_json)
            .collect(),
    };
    render(stdout, &report, json, |out| {
        output::bundle_dry_run(out, &request)
    })
}

/// Submit one prepared Bundle atomically and print the Hub's receipts.
pub(super) async fn import<W: Write>(
    client: &Client,
    file: String,
    variables: BTreeMap<String, String>,
    idempotency_key: Option<String>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let request = prepare_bundle(&file, &variables)?;
    let key = idempotency_key.unwrap_or_else(new_key);
    let response = client
        .import_bundle(&key, &request)
        .await
        .map_err(|error| runtime_idempotent(error, &key))?;
    render(stdout, &response, json, |out| {
        output::bundle_import(out, &response)
    })
}
