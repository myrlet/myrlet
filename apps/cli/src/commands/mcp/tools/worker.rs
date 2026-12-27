//! Worker-execution MCP tools over direct Hub HTTP (pull Worker lifecycle).

use protocol::{
    parse_arguments, ClaimTaskArgs, RegisterLinkArgs, ReportProgressArgs, ReportResultArgs,
    SettleOutcomeKind, SettleTaskArgs,
};
use serde_json::json;

use super::cli_message;
use crate::commands::pull;
use crate::commands::Env;

fn parse<T: for<'de> serde::Deserialize<'de>>(arguments: serde_json::Value) -> Result<T, String> {
    parse_arguments(arguments)
}

fn text<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("could not encode result: {error}"))
}

fn message(error: crate::CliError) -> String {
    cli_message(error)
}

pub(super) async fn claim_task(
    env: &Env<'_>,
    arguments: serde_json::Value,
) -> Result<String, String> {
    let args: ClaimTaskArgs = parse(arguments)?;
    let request = args.into_request()?;
    let claimed = pull::claim(env, request).await.map_err(message)?;
    text(&claimed.map(|(claim, _)| claim))
}

pub(super) async fn report_progress(
    env: &Env<'_>,
    arguments: serde_json::Value,
) -> Result<String, String> {
    let args: ReportProgressArgs = parse(arguments)?;
    let receipt = pull::report_progress_steps(
        env,
        &args.task_id,
        args.round_number,
        args.progress,
        args.observed_at_ms,
    )
    .await
    .map_err(message)?;
    text(&receipt)
}

pub(super) async fn report_result(
    env: &Env<'_>,
    arguments: serde_json::Value,
) -> Result<String, String> {
    let args: ReportResultArgs = parse(arguments)?;
    pull::report_result(
        env,
        &args.task_id,
        args.round_number,
        args.text,
        args.clear,
        args.usage,
        args.observed_at_ms,
    )
    .await
    .map_err(message)
}

pub(super) async fn register_link(
    env: &Env<'_>,
    arguments: serde_json::Value,
) -> Result<String, String> {
    let args: RegisterLinkArgs = parse(arguments)?;
    let receipt = pull::link(env, &args.task_id, &args.url, args.title)
        .await
        .map_err(message)?;
    text(&receipt)
}

pub(super) async fn settle_task(
    env: &Env<'_>,
    arguments: serde_json::Value,
) -> Result<String, String> {
    let args: SettleTaskArgs = parse(arguments)?;
    let outcome = SettleOutcomeKind::parse(&args.outcome)
        .ok_or_else(|| "outcome must be idle, finished, or failed".to_owned())?;
    let outcome = pull::SettleOutcome::from_parts(outcome, args.diagnostic);
    let receipts = pull::settle(env, &args.task_id, outcome, args.round_number)
        .await
        .map_err(message)?;
    text(&json!({
        "taskId": args.task_id,
        "outcome": args.outcome,
        "receipts": receipts,
    }))
}
