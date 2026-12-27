//! Self-driven pull-Worker lifecycle over direct Hub HTTP (no local Worker socket).
//!
//! The CLI keeps the per-Task record in the canonical `worker/tasks/<taskId>/task.json`
//! layout, so `claim`, `progress`, `result`, `attach`, `link`, `finish`, `fail`, and
//! `settle` work as separate processes without a resident `myrlet-worker` daemon.

use std::io::Write;
use std::path::Path;

use execution::{
    read_local_progress, read_result, stage_artifact, LocalProgress, LocalResult, LocalRound,
    LocalTaskRecord, PendingProgress, ProgressSnapshot, TaskStore,
};
use protocol::{
    ensure_private_dir, generate_artifact_id, generate_link_id, settle_lifecycle_events,
    ClaimRequest, DeliverableOutcome, InstanceLock, LifecycleEvent, LifecycleReceipt, LocalCommand,
    LocalReply, MyrletHome, ProgressFileDocument, ProgressReceipt, ProgressReportRequest,
    ProgressStep, ResultComparison, ResultReceipt, ResultReportRequest, RoundResultReceipt,
    RoundResultReport, SettleOutcomeKind, TaskContext, TaskId, TaskRuntimeFacts, TaskStatus, Usage,
    MAX_PROGRESS_REPORT_BYTES,
};
use worker_sdk::reporting::{HubReporter, ReportError};
use worker_sdk::setup::HubEndpoint;

use super::credential::resolve_home;
use super::{render, Env};
use crate::output;
use crate::CliError;

/// Lifecycle outcome requested by `myrlet finish`, `myrlet fail`, or `settle --idle`.
pub(super) enum SettleOutcome {
    Idle,
    Finished,
    Failed { diagnostic: Option<String> },
}

impl SettleOutcome {
    pub(super) fn from_parts(kind: SettleOutcomeKind, diagnostic: Option<String>) -> Self {
        match kind {
            SettleOutcomeKind::Idle => Self::Idle,
            SettleOutcomeKind::Finished => Self::Finished,
            SettleOutcomeKind::Failed => Self::Failed { diagnostic },
        }
    }
}

fn report_error(error: ReportError) -> CliError {
    CliError::Runtime(error.to_string())
}

fn worker_home(env: &Env<'_>) -> Result<MyrletHome, CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "direct Worker HTTP mode needs MYRLET_HOME with worker/credentials.json".to_owned(),
        )
    })?;
    resolve_home(home)
}

fn endpoint(env: &Env<'_>, home: &MyrletHome) -> Result<HubEndpoint, CliError> {
    HubEndpoint::from_credentials_file(
        env.hub_url,
        &home.worker_credentials(),
        env.hub_ca_file.map(Path::new),
    )
    .map_err(|error| CliError::Runtime(error.to_string()))
}

/// Open the direct-HTTP endpoint while holding the same per-Worker lock as the resident
/// Worker. Every direct write, including stdio MCP Worker tools, must keep this guard alive
/// across local persistence and the complete Hub request.
fn setup_locked(env: &Env<'_>) -> Result<(InstanceLock, MyrletHome, HubEndpoint), CliError> {
    let home = worker_home(env)?;
    let lock = InstanceLock::acquire(&home.worker_lock())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let endpoint = endpoint(env, &home)?;
    Ok((lock, home, endpoint))
}

fn open_store(home: &MyrletHome) -> Result<TaskStore, CliError> {
    TaskStore::open(home.worker_tasks_dir()).map_err(|error| CliError::Runtime(error.to_string()))
}

fn local_record(store: &TaskStore, task_id: &TaskId) -> Result<LocalTaskRecord, CliError> {
    store.get(task_id).ok_or_else(|| {
        CliError::Runtime(format!(
            "no local Task record for {task_id}; run `myrlet claim` first"
        ))
    })
}

fn next_stamp(previous: Option<i64>, now: i64) -> i64 {
    previous.map_or(now, |previous| now.max(previous.saturating_add(1)))
}

async fn flush_lifecycle(
    store: &TaskStore,
    reporter: &HubReporter,
    task_id: &TaskId,
) -> Result<Vec<LifecycleReceipt>, CliError> {
    let mut receipts = Vec::new();
    loop {
        let record = local_record(store, task_id)?;
        // The resident Worker can stop while its shim survives. The lock serializes
        // writers, but only Pull registers a start without a process identity. Never
        // replay even a pending report for a resident or an uncertain launch.
        if record.started_at_ms.is_none()
            || record.execution_ref.is_some()
            || record.shim_socket.is_some()
            || record.shim_pid.is_some()
        {
            return Err(CliError::Runtime(format!(
                "Task {task_id} is not a Pull execution; restart the resident Worker"
            )));
        }
        let Some(report) = record.lifecycle.head().cloned() else {
            break;
        };
        let receipt = reporter
            .post_lifecycle(None, task_id, &report)
            .await
            .map_err(report_error)?;
        if receipt.task_id != *task_id || receipt.seq != report.seq {
            return Err(CliError::Runtime("unexpected lifecycle receipt".to_owned()));
        }
        store
            .update(task_id, |record| {
                if record.lifecycle.head().map(|head| head.seq) == Some(receipt.seq) {
                    record.lifecycle.acknowledge(receipt.seq);
                    if let LifecycleEvent::Settle { round_number, .. } = &report.event {
                        if let Some(round) = record
                            .rounds
                            .iter_mut()
                            .find(|round| round.number == *round_number)
                        {
                            round.ended_at_ms = Some(report.observed_at_ms);
                        }
                    }
                    if matches!(report.event, LifecycleEvent::Finish) {
                        record.mark_finish_acked();
                        record.terminal_at_ms.get_or_insert_with(protocol::now_ms);
                    }
                }
            })
            .map_err(|error| CliError::Runtime(error.to_string()))?;
        receipts.push(receipt);
    }
    Ok(receipts)
}

async fn claimed_task(
    reporter: &HubReporter,
    task_id: &TaskId,
) -> Result<protocol::TaskRecord, CliError> {
    reporter
        .get_task(task_id)
        .await
        .map_err(report_error)?
        .ok_or_else(|| CliError::Runtime(format!("Hub no longer exposes Task {task_id}")))
}

/// Recover the exact queue before opening the initial Round. An idle Task also has no
/// open Round, but its original Begin and Settle must never be recreated.
async fn begin_round(
    store: &TaskStore,
    reporter: &HubReporter,
    task_id: &TaskId,
) -> Result<Option<u32>, CliError> {
    flush_lifecycle(store, reporter, task_id).await?;
    let record = local_record(store, task_id)?;
    if record.lifecycle_concluded() {
        return Err(CliError::Runtime("the claim has already ended".to_owned()));
    }
    if !record.rounds.is_empty() || record.lifecycle != execution::LifecycleQueue::default() {
        return Ok(record.open_round().map(|round| round.number));
    }
    // A fresh local record can also be a replay of a claim advanced by Remote MCP.
    // Never invent a missing sequence or send a second Begin to the Hub.
    let task = claimed_task(reporter, task_id).await?;
    if task.status != TaskStatus::Starting || task.rounds.observed != 0 {
        return Err(CliError::Runtime(
            "the Hub claim has advanced without a matching local lifecycle".to_owned(),
        ));
    }
    let now = protocol::now_ms();
    store
        .update(task_id, |record| {
            record.rounds.push(LocalRound::new(1, now));
            record.lifecycle.enqueue(
                LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
                now,
            );
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    flush_lifecycle(store, reporter, task_id).await?;
    Ok(Some(1))
}

/// Claim one Task and return the currently open Round for the CLI's runtime facts.
pub(super) async fn claim(
    env: &Env<'_>,
    args: ClaimRequest,
) -> Result<Option<(protocol::ClaimTaskResponse, Option<u32>)>, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let reporter = endpoint.reporter();
    let response = match args.explicit() {
        Some(request) => Some(reporter.claim(None, &request).await.map_err(report_error)?),
        None => {
            let request = args.next();
            reporter
                .claim_next(None, &request)
                .await
                .map_err(report_error)?
        }
    };
    let Some(response) = response else {
        return Ok(None);
    };
    let store = open_store(&home)?;
    ensure_private_dir(&home.worker_tasks_dir())
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let task_dir = home.worker_task_dir(&response.task_id);
    ensure_private_dir(&task_dir).map_err(|error| CliError::Runtime(error.to_string()))?;
    let mut record = LocalTaskRecord::new(
        response.task_id.clone(),
        response.slot_id.clone(),
        response.executor_kind,
        task_dir,
    );
    record.claim_context_snapshot = Some(response.context.clone());
    record.task_definition = Some(response.task.clone());
    record.started_at_ms = Some(protocol::now_ms());
    store
        .register_if_absent(record)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let round = begin_round(&store, &reporter, &response.task_id).await?;
    Ok(Some((response, round)))
}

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
pub(super) async fn report_progress_file(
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
pub(super) async fn report_progress_steps(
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

fn local_result_text(record: &LocalTaskRecord) -> Result<Option<String>, CliError> {
    match read_result(&record.result_path()) {
        LocalResult::Absent | LocalResult::Empty => Ok(None),
        LocalResult::Content(text) => Ok(Some(text)),
        LocalResult::Unreadable => Err(CliError::Runtime(
            "the local result.md could not be read completely".to_owned(),
        )),
    }
}

/// Reconcile the Task-wide `result.md` with the Hub Task Result.
pub(super) async fn sync_result(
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
pub(super) async fn report_result(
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

/// Stage and upload one Artifact directly to the Hub.
pub(super) async fn attach(
    env: &Env<'_>,
    task_id: &TaskId,
    path: &str,
) -> Result<protocol::ArtifactUploadReceipt, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let artifact_id = generate_artifact_id();
    let staged = stage_artifact(Path::new(path), &record.task_dir, &artifact_id)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let bytes = std::fs::read(&staged.staged_path)
        .map_err(|error| CliError::Runtime(format!("could not read staged Artifact: {error}")))?;
    let metadata = protocol::ArtifactRegistrationRequest {
        name: staged.name,
        media_type: staged.media_type,
        size_bytes: staged.size_bytes,
        sha256: staged.sha256,
        source_round_number: record.open_round().map(|round| round.number),
    };
    let receipt = endpoint
        .reporter()
        .put_artifact(None, task_id, &artifact_id, &metadata, bytes.into())
        .await
        .map_err(report_error)?;
    let _ = std::fs::remove_file(&staged.staged_path);
    Ok(receipt)
}

/// Register one external Link directly on the Hub.
pub(super) async fn link(
    env: &Env<'_>,
    task_id: &TaskId,
    url: &str,
    title: Option<String>,
) -> Result<protocol::LinkRegistrationReceipt, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let link_id = generate_link_id();
    let request = protocol::LinkRegistrationRequest {
        title,
        url: url.to_owned(),
        source_round_number: record.open_round().map(|round| round.number),
    };
    request
        .validate()
        .map_err(|error| CliError::Usage(error.to_string()))?;
    endpoint
        .reporter()
        .put_link(None, task_id, &link_id, &request)
        .await
        .map_err(report_error)
}

/// Apply one ordered lifecycle outcome directly.
pub(super) async fn settle(
    env: &Env<'_>,
    task_id: &TaskId,
    outcome: SettleOutcome,
    round_override: Option<u32>,
) -> Result<Vec<LifecycleReceipt>, CliError> {
    let (_lock, home, endpoint) = setup_locked(env)?;
    let store = open_store(&home)?;
    let reporter = endpoint.reporter();
    // A previous process may have lost the ACK for any prefix of the same operation.
    // Replay the exact durable queue and only then decide what (if anything) remains.
    let mut receipts = flush_lifecycle(&store, &reporter, task_id).await?;
    let record = local_record(&store, task_id)?;
    let (kind, diagnostic) = match outcome {
        SettleOutcome::Idle => (SettleOutcomeKind::Idle, None),
        SettleOutcome::Finished => (SettleOutcomeKind::Finished, None),
        SettleOutcome::Failed { diagnostic } => (SettleOutcomeKind::Failed, diagnostic),
    };
    let open_round = record.open_round().map(|round| round.number);
    if let Some(requested) = round_override {
        if record.rounds.last().map(|round| round.number) != Some(requested) {
            return Err(CliError::Runtime(format!("unexpected Round {requested}")));
        }
    }
    let task = claimed_task(&reporter, task_id).await?;
    if task.rounds.current != open_round
        || task.rounds.observed != record.rounds.last().map_or(0, |round| round.number)
    {
        return Err(CliError::Runtime(
            "the local Round differs from the Hub".to_owned(),
        ));
    }
    if record.finish_acked() || task.claim_released_at_ms.is_some() {
        return match (kind, task.status) {
            (SettleOutcomeKind::Finished, TaskStatus::Finished)
            | (SettleOutcomeKind::Failed, TaskStatus::Failed) => Ok(receipts),
            _ => Err(CliError::Runtime("the claim is not active".to_owned())),
        };
    }
    if open_round.is_some()
        && task.status == TaskStatus::Closing
        && kind != SettleOutcomeKind::Failed
    {
        return Err(CliError::Runtime(
            "cannot settle a closing Round idle".to_owned(),
        ));
    }
    if open_round.is_none() && !record.rounds.is_empty() {
        match kind {
            SettleOutcomeKind::Idle
                if matches!(task.status, TaskStatus::Idle | TaskStatus::Closing) =>
            {
                return Ok(receipts);
            }
            SettleOutcomeKind::Failed if task.status != TaskStatus::Failed => {
                return Err(CliError::Runtime("cannot fail a settled Round".to_owned()));
            }
            SettleOutcomeKind::Finished if round_override.is_some() => {
                return Err(CliError::Runtime(
                    "the requested Round has already settled".to_owned(),
                ));
            }
            _ => {}
        }
    }
    let events = settle_lifecycle_events(kind, open_round, Some(task.status), diagnostic)
        .map_err(|error| CliError::Runtime(error.to_owned()))?;
    if let Some(LifecycleEvent::Terminated { diagnostic }) = events.first() {
        if diagnostic.len() > protocol::MAX_FAILURE_DIAGNOSTIC_BYTES {
            return Err(CliError::Usage(
                "failure diagnostic exceeds 2 KiB".to_owned(),
            ));
        }
    }
    // Publish the entire plan in one task.json replacement: a crash cannot lose Finish
    // between persisting a terminated settlement and its required claim release.
    let now = protocol::now_ms();
    store
        .update(task_id, |record| {
            for event in events {
                if matches!(event, LifecycleEvent::Finish) {
                    record.mark_finish_pending_at(now);
                }
                record.lifecycle.enqueue(event, now);
            }
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    receipts.extend(flush_lifecycle(&store, &reporter, task_id).await?);
    Ok(receipts)
}

/// Execute one execution-local command over direct Hub HTTP when no Worker socket exists.
pub(super) async fn execute_local_direct<W: Write>(
    env: &Env<'_>,
    command: LocalCommand,
    json: bool,
    stdout: &mut W,
) -> Result<(), CliError> {
    let reply = match command {
        LocalCommand::Progress { task_id } => {
            let receipt = report_progress_file(env, &task_id).await?;
            LocalReply {
                operation: "progress".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: format!(
                    "Progress accepted for Round {} (duplicate: {})",
                    receipt.round_number, receipt.duplicate
                ),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::ResultSync { task_id } => {
            let receipt = sync_result(env, &task_id).await?;
            LocalReply {
                operation: "result_sync".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: format!(
                    "Task Result reconciled (cleared: {}, duplicate: {})",
                    receipt.cleared, receipt.duplicate
                ),
                hub_sha256: receipt.result_sha256,
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::ResultStatus { task_id } => {
            let home = worker_home(env)?;
            let endpoint = endpoint(env, &home)?;
            let store = open_store(&home)?;
            let record = local_record(&store, &task_id)?;
            let local = local_result_text(&record)?;
            let hub = endpoint
                .reporter()
                .get_result(&task_id)
                .await
                .map_err(report_error)?;
            let outcome = match (&local, &hub.text) {
                (None, None) => ResultComparison::Absent,
                (Some(local), None) => {
                    let _ = local;
                    ResultComparison::MissingRemotely
                }
                (None, Some(_)) => ResultComparison::MissingLocally,
                (Some(local), Some(hub)) if local == hub => ResultComparison::Equal,
                (Some(_), Some(_)) => ResultComparison::Different,
            };
            LocalReply {
                operation: "result_status".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: outcome.as_str().to_owned(),
                hub_sha256: hub.result_sha256,
                local_sha256: local.as_deref().map(protocol::result_sha256),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::ResultCheck { task_id } => {
            let home = worker_home(env)?;
            endpoint(env, &home)?;
            let store = open_store(&home)?;
            let record = local_record(&store, &task_id)?;
            let local = read_result(&record.result_path());
            LocalReply {
                operation: "result_check".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: None,
                outcome: "advisory only; warnings never block sync or finish".to_owned(),
                warnings: execution::check_markdown(&local),
                local_sha256: execution::local_result_text(&local).map(protocol::result_sha256),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::Attach { task_id, path } => {
            let receipt = attach(env, &task_id, &path).await?;
            LocalReply {
                operation: "attach".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(receipt.confirmed),
                outcome: if receipt.confirmed {
                    "the Hub verified and stored the Artifact".to_owned()
                } else {
                    "the Artifact upload is pending".to_owned()
                },
                deliverable_outcome: Some(if receipt.confirmed {
                    DeliverableOutcome::Confirmed
                } else {
                    DeliverableOutcome::Pending
                }),
                artifact_id: Some(receipt.artifact_id),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::Detach {
            task_id,
            artifact_id,
        } => {
            let (_lock, _, endpoint) = setup_locked(env)?;
            endpoint
                .reporter()
                .delete_artifact(None, &task_id, &artifact_id)
                .await
                .map_err(report_error)?;
            LocalReply {
                operation: "detach".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: "the Hub removed the Artifact".to_owned(),
                deliverable_outcome: Some(DeliverableOutcome::Confirmed),
                artifact_id: Some(artifact_id),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::Link {
            task_id,
            url,
            title,
        } => {
            let receipt = link(env, &task_id, &url, title).await?;
            LocalReply {
                operation: "link".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: "the Hub stored the Link".to_owned(),
                deliverable_outcome: Some(DeliverableOutcome::Confirmed),
                link_id: Some(receipt.link_id),
                ..LocalReply::rejected_unknown("")
            }
        }
        LocalCommand::Unlink { task_id, link_id } => {
            let (_lock, _, endpoint) = setup_locked(env)?;
            endpoint
                .reporter()
                .delete_link(None, &task_id, &link_id)
                .await
                .map_err(report_error)?;
            LocalReply {
                operation: "unlink".to_owned(),
                task_id: task_id.to_string(),
                local_receipt: true,
                hub_confirmed: Some(true),
                outcome: "the Hub removed the Link".to_owned(),
                deliverable_outcome: Some(DeliverableOutcome::Confirmed),
                link_id: Some(link_id),
                ..LocalReply::rejected_unknown("")
            }
        }
        _ => {
            return Err(CliError::Usage(
                "this command requires the local Worker control socket".to_owned(),
            ))
        }
    };
    render(stdout, &reply, json, |out| output::local_reply(out, &reply))
}

/// CLI `claim`: print the claimed Task and Context, or report that none is eligible.
pub(super) async fn run_claim<W: Write>(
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
pub(super) async fn run_settle<W: Write>(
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
