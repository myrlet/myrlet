//! CLI entry points for `claim`, `finish`, `fail`, and `settle --idle`.

use std::io::Write;

use protocol::{ClaimRequest, TaskContext, TaskId, TaskRuntimeFacts};

use super::super::credential::resolve_home;
use super::super::Env;
use super::lifecycle::{claim, settle, SettleOutcome};
use crate::CliError;

/// CLI `claim`: print the claimed Task and Context, or report that none is eligible.
pub(crate) async fn run_claim<W: Write>(
    env: &Env<'_>,
    args: ClaimRequest,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let claimed = claim(env, args).await?;
    match claimed {
        None => {
            if json {
                crate::output::to_json(stdout, &serde_json::Value::Null)
                    .map_err(|error| CliError::Runtime(error.to_string()))
            } else {
                writeln!(stdout, "No eligible Task is available.")
                    .map_err(|error| CliError::Runtime(error.to_string()))
            }
        }
        Some((claim, round)) => {
            if json {
                crate::output::to_json(stdout, &claim)
                    .map_err(|error| CliError::Runtime(error.to_string()))
            } else {
                let home = resolve_home(
                    env.home
                        .ok_or_else(|| CliError::Usage("MYRLET_HOME is required".to_owned()))?,
                )?;
                let task_dir = home.worker_task_dir(&claim.task_id);
                let context = TaskContext::new(
                    claim.task_id.clone(),
                    &claim.context,
                    claim.task.clone(),
                    TaskRuntimeFacts::new(task_dir.to_string_lossy().into_owned(), round),
                );
                stdout
                    .write_all(context.to_markdown().as_bytes())
                    .map_err(|error| CliError::Runtime(error.to_string()))
            }
        }
    }
}

/// CLI `finish` / `fail` / `settle --idle` output.
pub(crate) async fn run_settle<W: Write>(
    env: &Env<'_>,
    task_id: TaskId,
    outcome: SettleOutcome,
    round: Option<u32>,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let receipts = settle(env, &task_id, outcome, round).await?;
    if json {
        crate::output::to_json(stdout, &receipts)
            .map_err(|error| CliError::Runtime(error.to_string()))
    } else {
        writeln!(
            stdout,
            "Task {task_id}: lifecycle accepted ({} receipt(s))",
            receipts.len()
        )
        .map_err(|error| CliError::Runtime(error.to_string()))
    }
}
