//! Task and Round Result reconciliation over direct Hub HTTP.

use execution::{read_result, LocalResult, LocalTaskRecord, TaskStore};
use protocol::{
    ResultReceipt, ResultReportRequest, RoundResultReceipt, RoundResultReport, TaskId, Usage,
};
use worker_sdk::reporting::HubReporter;

use super::super::Env;
use super::setup::{local_record, next_stamp, open_store, report_error, setup_locked};
use crate::CliError;

pub(crate) fn local_result_text(record: &LocalTaskRecord) -> Result<Option<String>, CliError> {
    match read_result(&record.result_path()) {
        LocalResult::Absent | LocalResult::Empty => Ok(None),
        LocalResult::Content(text) => Ok(Some(text)),
        LocalResult::Unreadable => Err(CliError::Runtime(
            "the local result.md could not be read completely".to_owned(),
        )),
    }
}

/// Reconcile the Task-wide `result.md` with the Hub Task Result.
pub(crate) async fn sync_result(
    env: &Env<'_>,
    task_id: &TaskId,
) -> Result<ResultReceipt, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let text = local_result_text(&record)?;
    send_task_result(&store, &endpoint.reporter(), task_id, text, None).await
}

async fn send_task_result(
    store: &TaskStore,
    reporter: &HubReporter,
    task_id: &TaskId,
    text: Option<String>,
    requested_stamp: Option<i64>,
) -> Result<ResultReceipt, CliError> {
    let record = local_record(store, task_id)?;
    let now = protocol::now_ms();
    let observed_at_ms =
        requested_stamp.unwrap_or_else(|| next_stamp(record.last_result_observed_ms, now));
    let pending = execution::PendingResult::new(observed_at_ms, text.clone());
    let request = ResultReportRequest {
        observed_at_ms,
        text: Some(text),
    };
    request
        .validate()
        .map_err(|error| CliError::Usage(error.to_string()))?;
    let digest = record
        .result_pending
        .as_ref()
        .map_or(&record.result_acked_sha256, |value| &value.sha256);
    if record.last_result_observed_ms.is_some_and(|previous| {
        observed_at_ms < previous || (observed_at_ms == previous && digest != &pending.sha256)
    }) {
        return Err(CliError::Runtime("stale Result observation".to_owned()));
    }
    store
        .update(task_id, |record| {
            record.last_result_observed_ms = Some(observed_at_ms);
            record.result_pending = Some(pending);
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let receipt = reporter
        .post_result(None, task_id, &request)
        .await
        .map_err(report_error)?;
    store
        .update(task_id, |record| {
            record.result_pending = None;
            record.result_acked_sha256 = receipt.result_sha256.clone();
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    Ok(receipt)
}

/// Report Task Result or Round Result for the stdio MCP tool.
pub(crate) async fn report_result(
    env: &Env<'_>,
    task_id: &TaskId,
    round_number: Option<u32>,
    text: Option<String>,
    clear: bool,
    usage: Option<Usage>,
    observed_at_ms: Option<i64>,
) -> Result<String, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let reporter = endpoint.reporter();
    let now = protocol::now_ms();
    if let Some(round) = round_number {
        let text = match text {
            Some(text) => Some(text),
            None => local_result_text(&record)?,
        };
        let observed_at_ms = observed_at_ms.unwrap_or(now);
        let report = RoundResultReport {
            observed_at_ms,
            text,
            usage,
            tool_duration_ms: None,
            tool_call_count: None,
            tool_error_count: None,
        };
        let receipt: RoundResultReceipt = reporter
            .post_round_result(None, task_id, round, &report)
            .await
            .map_err(report_error)?;
        return serde_json::to_string(&receipt)
            .map_err(|error| CliError::Runtime(error.to_string()));
    }
    let text = if clear {
        None
    } else {
        match text {
            Some(text) => Some(text),
            None => local_result_text(&record)?,
        }
    };
    let receipt = send_task_result(&store, &reporter, task_id, text, observed_at_ms).await?;
    serde_json::to_string(&receipt).map_err(|error| CliError::Runtime(error.to_string()))
}
