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
    ensure_private_dir, generate_artifact_id, generate_link_id, DeliverableOutcome, LifecycleEvent,
    LifecycleReceipt, LocalCommand, LocalReply, MyrletHome, ProgressFileDocument, ProgressReceipt,
    ProgressReportRequest, ProgressStep, ResultComparison, ResultReceipt, ResultReportRequest,
    RoundEndReason, RoundResultReceipt, RoundResultReport, SlotId, TaskContext, TaskId,
    TaskRuntimeFacts, Usage, MAX_PROGRESS_REPORT_BYTES,
};
use worker_sdk::reporting::{HubReporter, ReportError};
use worker_sdk::setup::HubEndpoint;

use super::credential::resolve_home;
use super::{render, Env};
use crate::output;
use crate::CliError;

/// Parsed claim parameters shared by the CLI verb and the stdio MCP tool.
pub(super) struct ClaimArgs {
    pub task_id: Option<TaskId>,
    pub slot_id: Option<SlotId>,
    pub capabilities: Vec<String>,
    pub executor_kind: Option<protocol::ExecutorKind>,
}

/// Lifecycle outcome requested by `myrlet finish`, `myrlet fail`, or `settle --idle`.
pub(super) enum SettleOutcome {
    Idle,
    Finished,
    Failed { diagnostic: Option<String> },
}

fn report_error(error: ReportError) -> CliError {
    CliError::Runtime(error.to_string())
}

fn setup(env: &Env<'_>) -> Result<(MyrletHome, HubEndpoint), CliError> {
    let home = env.home.ok_or_else(|| {
        CliError::Usage(
            "direct Worker HTTP mode needs MYRLET_HOME with worker/credentials.json".to_owned(),
        )
    })?;
    let home = resolve_home(home)?;
    let endpoint = HubEndpoint::from_credentials_file(
        env.hub_url,
        &home.worker_credentials(),
        env.hub_ca_file.map(Path::new),
    )
    .map_err(|error| CliError::Runtime(error.to_string()))?;
    Ok((home, endpoint))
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
        let Some(record) = store.get(task_id) else {
            return Err(CliError::Runtime(format!(
                "no local Task record for {task_id}"
            )));
        };
        let Some(report) = record.lifecycle.head().cloned() else {
            break;
        };
        let receipt = reporter
            .post_lifecycle_direct(task_id, &report)
            .await
            .map_err(report_error)?;
        receipts.push(receipt.clone());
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
    }
    Ok(receipts)
}

fn enqueue_lifecycle(
    store: &TaskStore,
    task_id: &TaskId,
    event: LifecycleEvent,
    observed_at_ms: i64,
) -> Result<(), CliError> {
    store
        .update(task_id, |record| {
            record.lifecycle.enqueue(event, observed_at_ms);
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?
        .ok_or_else(|| CliError::Runtime(format!("no local Task record for {task_id}")))?;
    Ok(())
}

async fn begin_round(
    store: &TaskStore,
    reporter: &HubReporter,
    task_id: &TaskId,
) -> Result<(), CliError> {
    let now = protocol::now_ms();
    store
        .update(task_id, |record| {
            if record.open_round().is_none() {
                record.rounds.push(LocalRound::new(1, now));
                record.lifecycle.enqueue(
                    LifecycleEvent::Begin {
                        round_number: 1,
                        request_id: None,
                    },
                    now,
                );
            }
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    flush_lifecycle(store, reporter, task_id).await?;
    Ok(())
}

/// Claim one Task (next eligible or explicit) and persist its local record with Round 1 open.
pub(super) async fn claim(
    env: &Env<'_>,
    args: ClaimArgs,
) -> Result<Option<protocol::ClaimTaskResponse>, CliError> {
    let (home, endpoint) = setup(env)?;
    let reporter = endpoint.reporter();
    let response = match args.task_id {
        Some(task_id) => {
            let slot_id = args.slot_id.unwrap_or_else(|| SlotId::new("slot-1"));
            let request = protocol::ClaimTaskRequest {
                task_id,
                slot_id,
                executor_kind: args.executor_kind,
            };
            Some(
                reporter
                    .claim_direct(&request, &args.capabilities)
                    .await
                    .map_err(report_error)?,
            )
        }
        None => {
            let request = protocol::ClaimNextRequest {
                slot_id: args.slot_id,
                executor_kind: args.executor_kind,
                capabilities: args.capabilities,
            };
            reporter
                .claim_next_direct(&request)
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
    let task_dir_text = task_dir.to_string_lossy().into_owned();
    let mut record = LocalTaskRecord::new(
        response.task_id.clone(),
        response.slot_id.clone(),
        response.executor_kind,
        task_dir,
    );
    record.claim_context_snapshot = Some(response.context.clone());
    record.task_definition = Some(response.task.clone());
    record.started_at_ms = Some(protocol::now_ms());
    let inserted = store
        .register_if_absent(record)
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    if inserted {
        begin_round(&store, &reporter, &response.task_id).await?;
    }
    let _ = task_dir_text;
    Ok(Some(response))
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
    let (home, endpoint) = setup(env)?;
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
    let pending = PendingProgress {
        round_number: round,
        observed_at_ms,
        sha256: snapshot.sha256.clone(),
        report: snapshot.document.clone(),
    };
    store
        .update(task_id, |record| {
            let state = record.round_progress_mut(round);
            state.pending = Some(pending.clone());
            state.last_observed_ms = Some(observed_at_ms);
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let request = progress_request(round, observed_at_ms, snapshot.document)?;
    let receipt = reporter
        .post_progress_direct(task_id, &request)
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
    steps: Option<Vec<ProgressStep>>,
    observed_at_ms: Option<i64>,
) -> Result<ProgressReceipt, CliError> {
    let (home, endpoint) = setup(env)?;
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
    let document = match steps {
        Some(steps) => ProgressFileDocument { progress: steps },
        None => {
            let path = record.round_progress_path(round);
            match read_local_progress(&path) {
                LocalProgress::Report(snapshot) => {
                    return send_progress(
                        &store,
                        &endpoint.reporter(),
                        task_id,
                        round,
                        snapshot,
                        observed_at_ms,
                    )
                    .await
                }
                LocalProgress::Absent => {
                    return Err(CliError::Runtime(format!(
                        "no progress argument and no progress file at {}",
                        path.display()
                    )))
                }
                LocalProgress::Invalid(error) => return Err(CliError::Runtime(error.to_string())),
            }
        }
    };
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
    let (home, endpoint) = setup(env)?;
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
    store
        .update(task_id, |record| {
            record.last_result_observed_ms = Some(observed_at_ms);
            record.result_pending = Some(pending.clone());
        })
        .map_err(|error| CliError::Runtime(error.to_string()))?;
    let request = ResultReportRequest {
        observed_at_ms,
        text: Some(text),
    };
    let receipt = reporter
        .post_result_direct(task_id, &request)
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
    let (home, endpoint) = setup(env)?;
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
            .post_round_result_direct(task_id, round, &report)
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
    let (home, endpoint) = setup(env)?;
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
        .put_artifact_direct(task_id, &artifact_id, &metadata, bytes)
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
    let (home, endpoint) = setup(env)?;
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
        .put_link_direct(task_id, &link_id, &request)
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
    let (home, endpoint) = setup(env)?;
    let store = open_store(&home)?;
    let record = local_record(&store, task_id)?;
    let open_round = round_override.or(record.open_round().map(|round| round.number));
    let now = protocol::now_ms();
    match outcome {
        SettleOutcome::Idle => {
            let round = open_round
                .ok_or_else(|| CliError::Runtime("no open Round to settle".to_owned()))?;
            enqueue_lifecycle(
                &store,
                task_id,
                LifecycleEvent::Settle {
                    round_number: round,
                    reason: RoundEndReason::Idle,
                },
                now,
            )?;
        }
        SettleOutcome::Finished => {
            if let Some(round) = open_round {
                enqueue_lifecycle(
                    &store,
                    task_id,
                    LifecycleEvent::Settle {
                        round_number: round,
                        reason: RoundEndReason::Idle,
                    },
                    now,
                )?;
            }
            enqueue_lifecycle(&store, task_id, LifecycleEvent::Finish, now)?;
        }
        SettleOutcome::Failed { diagnostic } => {
            if let Some(round) = open_round {
                enqueue_lifecycle(
                    &store,
                    task_id,
                    LifecycleEvent::Settle {
                        round_number: round,
                        reason: RoundEndReason::Terminated,
                    },
                    now,
                )?;
            } else {
                enqueue_lifecycle(
                    &store,
                    task_id,
                    LifecycleEvent::Terminated {
                        diagnostic: diagnostic
                            .unwrap_or_else(|| "pull Worker reported failure".to_owned()),
                    },
                    now,
                )?;
            }
            enqueue_lifecycle(&store, task_id, LifecycleEvent::Finish, now)?;
        }
    }
    flush_lifecycle(&store, &endpoint.reporter(), task_id).await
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
            let (home, endpoint) = setup(env)?;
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
            let (home, _) = setup(env)?;
            let store = open_store(&home)?;
            let record = local_record(&store, &task_id)?;
            match read_result(&record.result_path()) {
                LocalResult::Unreadable => {
                    return Err(CliError::Runtime(
                        "result.md could not be read safely; preserve the Hub copy".to_owned(),
                    ))
                }
                _ => LocalReply {
                    operation: "result_check".to_owned(),
                    task_id: task_id.to_string(),
                    local_receipt: true,
                    hub_confirmed: None,
                    outcome: "result.md is readable".to_owned(),
                    ..LocalReply::rejected_unknown("")
                },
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
            let (_, endpoint) = setup(env)?;
            endpoint
                .reporter()
                .delete_artifact_direct(&task_id, &artifact_id)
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
            let (_, endpoint) = setup(env)?;
            endpoint
                .reporter()
                .delete_link_direct(&task_id, &link_id)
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
    args: ClaimArgs,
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
        Some(claim) => {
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
                    TaskRuntimeFacts::new(task_dir.to_string_lossy().into_owned(), Some(1)),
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
