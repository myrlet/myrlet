//! Worker-execution MCP tools over direct Hub HTTP (pull Worker lifecycle).

use protocol::{ExecutorKind, ProgressStep, SlotId, TaskId, Usage};
use serde::Deserialize;
use serde_json::json;

use super::cli_message;
use crate::commands::pull::{self, ClaimArgs, SettleOutcome};
use crate::commands::Env;
use crate::CliError;

fn parse<T: for<'de> Deserialize<'de>>(arguments: serde_json::Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|error| format!("invalid arguments: {error}"))
}

fn text<T: serde::Serialize>(value: &T) -> Result<String, String> {
    serde_json::to_string(value).map_err(|error| format!("could not encode result: {error}"))
}

fn message(error: CliError) -> String {
    cli_message(error)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ClaimTaskArgs {
    task_id: Option<TaskId>,
    slot_id: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    executor_kind: Option<ExecutorKind>,
}

pub(super) async fn claim_task(
    env: &Env<'_>,
    arguments: serde_json::Value,
) -> Result<String, String> {
    let args: ClaimTaskArgs = parse(arguments)?;
    let slot_id = args
        .slot_id
        .map(|raw| {
            let id = SlotId::new(raw);
            if id.index().is_some() {
                Ok(id)
            } else {
                Err("slot_id must be slot-1 through slot-256".to_owned())
            }
        })
        .transpose()?;
    let claimed = pull::claim(
        env,
        ClaimArgs {
            task_id: args.task_id,
            slot_id,
            capabilities: args.capabilities,
            executor_kind: args.executor_kind,
        },
    )
    .await
    .map_err(message)?;
    text(&claimed)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ReportProgressArgs {
    task_id: TaskId,
    #[serde(alias = "roundNumber")]
    round_number: Option<u32>,
    #[serde(alias = "steps")]
    progress: Option<Vec<ProgressStep>>,
    observed_at_ms: Option<i64>,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct ReportResultArgs {
    task_id: TaskId,
    #[serde(alias = "roundNumber")]
    round_number: Option<u32>,
    #[serde(alias = "result", alias = "result_text")]
    text: Option<String>,
    #[serde(default)]
    clear: bool,
    usage: Option<Usage>,
    observed_at_ms: Option<i64>,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct RegisterLinkArgs {
    task_id: TaskId,
    url: String,
    title: Option<String>,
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

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
pub(super) struct SettleTaskArgs {
    task_id: TaskId,
    #[serde(alias = "status")]
    outcome: String,
    diagnostic: Option<String>,
    round_number: Option<u32>,
}

pub(super) async fn settle_task(
    env: &Env<'_>,
    arguments: serde_json::Value,
) -> Result<String, String> {
    let args: SettleTaskArgs = parse(arguments)?;
    let outcome = match args.outcome.as_str() {
        "idle" => SettleOutcome::Idle,
        "finished" => SettleOutcome::Finished,
        "failed" => SettleOutcome::Failed {
            diagnostic: args.diagnostic,
        },
        _ => return Err("outcome must be idle, finished, or failed".to_owned()),
    };
    let receipts = pull::settle(env, &args.task_id, outcome, args.round_number)
        .await
        .map_err(message)?;
    text(&json!({
        "taskId": args.task_id,
        "outcome": args.outcome,
        "receipts": receipts,
    }))
}
