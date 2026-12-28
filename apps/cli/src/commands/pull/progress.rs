//! Progress file reconciliation over direct Hub HTTP.

use execution::{read_local_progress, LocalProgress, PendingProgress, ProgressSnapshot, TaskStore};
use protocol::{
    ProgressFileDocument, ProgressReceipt, ProgressReportRequest, ProgressStep, TaskId,
    MAX_PROGRESS_REPORT_BYTES,
};
use worker_sdk::reporting::HubReporter;

use super::super::Env;
use super::setup::{local_record, next_stamp, open_store, report_error, setup_locked};
use crate::CliError;

fn progress_request(
    round_number: u32,
    observed_at_ms: i64,
    document: ProgressFileDocument,
) -> Result<ProgressReportRequest, CliError> {
    document
        .validate_steps()
        .map_err(|error| CliError::Usage(error.to_string()))?;
    if document
        .canonical_bytes()
        .map_err(|error| CliError::Usage(error.to_string()))?
        .len()
        > MAX_PROGRESS_REPORT_BYTES
    {
        return Err(CliError::Usage(
            "normalized progress report exceeds the 16 KiB bound".to_owned(),
        ));
    }
    Ok(ProgressReportRequest {
        observed_at_ms,
        round_number,
        report: document,
    })
}

/// Report the local `rounds/<n>/progress.json` of the open Round.
pub(crate) async fn report_progress_file(
    env: &Env<'_>,
    task_id: &TaskId,
) -> Result<ProgressReceipt, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let round = record
        .open_round()
        .map(|round| round.number)
        .ok_or_else(|| {
            CliError::Runtime("no open Round; claim the Task before reporting progress".to_owned())
        })?;
    let path = record.round_progress_path(round);
    let snapshot = match read_local_progress(&path) {
        LocalProgress::Report(snapshot) => snapshot,
        LocalProgress::Absent => {
            return Err(CliError::Runtime(format!(
                "no progress file at {}",
                path.display()
            )))
        }
        LocalProgress::Invalid(error) => return Err(CliError::Runtime(error.to_string())),
    };
    send_progress(&store, &endpoint.reporter(), task_id, round, snapshot, None).await
}

async fn send_progress(
    store: &TaskStore,
    reporter: &HubReporter,
    task_id: &TaskId,
    round: u32,
    snapshot: ProgressSnapshot,
    requested_stamp: Option<i64>,
) -> Result<ProgressReceipt, CliError> {
    let record = local_record(store, task_id)?;
    let now = protocol::now_ms();
    let observed_at_ms = requested_stamp.unwrap_or_else(|| {
        next_stamp(
            record
                .round_progress(round)
                .and_then(|state| state.last_observed_ms),
            now,
        )
    });
    if record.open_round().map(|open| open.number) != Some(round) {
        return Err(CliError::Runtime(format!("unexpected Round {round}")));
    }
    if let Some(state) = record.round_progress(round) {
        let digest = state
            .pending
            .as_ref()
            .map(|pending| &pending.sha256)
            .or(state.acked_sha256.as_ref());
        if state.last_observed_ms.is_some_and(|previous| {
            observed_at_ms < previous
                || (observed_at_ms == previous && digest != Some(&snapshot.sha256))
        }) {
            return Err(CliError::Runtime("stale Progress observation".to_owned()));
        }
    }
    let pending = PendingProgress::new(round, observed_at_ms, &snapshot);
    let request = progress_request(round, observed_at_ms, snapshot.document)?;
    store
        .update(task_id, |record| {
            let state = record.round_progress_mut(round);
            state.pending = Some(pending);
            state.last_observed_ms = Some(observed_at_ms);
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let receipt = reporter
        .post_progress(None, task_id, &request)
        .await
        .map_err(report_error)?;
    store
        .update(task_id, |record| {
            let state = record.round_progress_mut(round);
            state.acked_sha256 = Some(snapshot.sha256.clone());
            state.pending = None;
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    Ok(receipt)
}

/// Report an explicit Progress step list (used by the stdio MCP tool).
pub(crate) async fn report_progress_steps(
    env: &Env<'_>,
    task_id: &TaskId,
    round_number: Option<u32>,
    steps: Vec<ProgressStep>,
    observed_at_ms: Option<i64>,
) -> Result<ProgressReceipt, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let round = match round_number {
        Some(round) => round,
        None => record
            .open_round()
            .map(|round| round.number)
            .ok_or_else(|| {
                CliError::Runtime(
                    "no open Round; claim the Task before reporting progress".to_owned(),
                )
            })?,
    };
    let document = ProgressFileDocument { progress: steps };
    let snapshot =
        ProgressSnapshot::of(&document).map_err(|error| CliError::Usage(error.to_string()))?;
    send_progress(
        &store,
        &endpoint.reporter(),
        task_id,
        round,
        snapshot,
        observed_at_ms,
    )
    .await
}
