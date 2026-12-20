//! Worker-execution MCP tools: claim, progress, result, link, and ordered lifecycle settle
//! executed in-process for an authenticated Worker credential.

use protocol::{
    generate_link_id, ClaimNextRequest, ClaimTaskRequest, ClaimTaskResponse, ExecutorKind,
    LifecycleEvent, LifecycleReceipt, LifecycleReport, LinkRegistrationRequest,
    ProgressFileDocument, ProgressReportRequest, ProgressStep, ResultReportRequest,
    RoundResultReport, SlotId, TaskId, Usage, WorkerId,
};
use serde::Deserialize;
use serde_json::{json, Value};
use store::access::WorkerProof;
use store::StoreError;

use super::{api, text, CallError};
use crate::error::ApiError;
use crate::state::{now_ms, HubState};

fn parse<T: for<'de> Deserialize<'de>>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|error| format!("invalid arguments: {error}"))
}

fn store_error(error: StoreError) -> String {
    api(ApiError::from(error))
}

fn publish(state: &HubState, events: Vec<protocol::HubEventEnvelope>) {
    state.publish_events(events);
}

pub(crate) async fn call(
    state: &HubState,
    worker_id: &WorkerId,
    credential: &str,
    name: &str,
    arguments: Option<Value>,
) -> Result<String, CallError> {
    let arguments = arguments.unwrap_or_else(|| json!({}));
    if !arguments.is_object() {
        return Err(CallError::Failed(
            "tool arguments must be a JSON object".to_owned(),
        ));
    }
    // Reuse the direct-HTTP Worker fence boundary: hold the per-Worker fence across the
    // complete tool mutation and re-check that no WSS connection installed after
    // authentication. Any live connection makes this unfenced bearer path unavailable.
    let fence = state.fence(worker_id).await;
    if state.current_connection(worker_id).is_some() {
        drop(fence);
        return Err(CallError::Failed(
            "a live Worker WSS connection is active; Worker-execution MCP tools are available only in direct-HTTP mode without a live connection".to_owned(),
        ));
    }
    let proof = WorkerProof::new(worker_id.clone(), credential);
    if let Err(error) = state.store.verify_worker_credential(proof).await {
        drop(fence);
        return Err(CallError::Failed(store_error(error)));
    }
    let result = match name {
        "myrlet_claim_task" => claim_task(state, worker_id, parse(arguments)).await,
        "myrlet_report_progress" => report_progress(state, worker_id, parse(arguments)).await,
        "myrlet_report_result" => report_result(state, worker_id, parse(arguments)).await,
        "myrlet_register_link" => register_link(state, worker_id, parse(arguments)).await,
        "myrlet_settle_task" => settle_task(state, worker_id, parse(arguments)).await,
        _ => return Err(CallError::UnknownTool(name.to_owned())),
    };
    drop(fence);
    result.map_err(CallError::Failed)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct ClaimTaskArgs {
    task_id: Option<TaskId>,
    slot_id: Option<String>,
    #[serde(default)]
    capabilities: Vec<String>,
    executor_kind: Option<ExecutorKind>,
}

async fn claim_task(
    state: &HubState,
    worker_id: &WorkerId,
    args: Result<ClaimTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let slot_id = match args.slot_id {
        Some(raw) => {
            let id = SlotId::new(raw);
            if id.index().is_some() {
                Some(id)
            } else {
                return Err("slot_id must be slot-1 through slot-256".to_owned());
            }
        }
        None => None,
    };
    let now = now_ms();
    let claimed: Option<ClaimTaskResponse> = match args.task_id {
        Some(task_id) => {
            let request = ClaimTaskRequest {
                task_id,
                slot_id: slot_id.unwrap_or_else(|| SlotId::new("slot-1")),
                executor_kind: args.executor_kind,
                capabilities: args.capabilities,
            };
            Some(
                state
                    .store
                    .claim_task_with_capabilities(worker_id.clone(), request, now)
                    .await
                    .map_err(store_error)?
                    .0,
            )
        }
        None => {
            let request = ClaimNextRequest {
                slot_id,
                executor_kind: args.executor_kind,
                capabilities: args.capabilities,
            };
            state
                .store
                .claim_next(worker_id.clone(), request, now)
                .await
                .map_err(store_error)?
                .map(|(response, _)| response)
        }
    };
    let Some(response) = claimed else {
        return text(&Option::<ClaimTaskResponse>::None);
    };
    // Only a fresh claim opens Round 1. A replayed claim that already advanced through
    // Begin must return the committed response without submitting a duplicate report.
    let lifecycle = state
        .store
        .claim_lifecycle_state(worker_id.clone(), response.task_id.clone())
        .await
        .map_err(store_error)?;
    if lifecycle.seq == 0 && lifecycle.task_status == Some(protocol::TaskStatus::Starting) {
        let now = now_ms();
        let report = LifecycleReport {
            seq: 1,
            observed_at_ms: now,
            event: LifecycleEvent::Begin {
                round_number: 1,
                request_id: None,
            },
        };
        let (_, events) = state
            .store
            .report_lifecycle(worker_id.clone(), response.task_id.clone(), report, now)
            .await
            .map_err(store_error)?;
        publish(state, events);
    }
    crate::wakeup::request_wakeup(state);
    text(&response)
}

async fn open_round(
    state: &HubState,
    worker_id: &WorkerId,
    task_id: &TaskId,
) -> Result<Option<u32>, String> {
    Ok(state
        .store
        .claim_lifecycle_state(worker_id.clone(), task_id.clone())
        .await
        .map_err(store_error)?
        .open_round)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct ReportProgressArgs {
    task_id: TaskId,
    #[serde(alias = "roundNumber")]
    round_number: Option<u32>,
    #[serde(alias = "steps")]
    progress: Vec<ProgressStep>,
    observed_at_ms: Option<i64>,
}

async fn report_progress(
    state: &HubState,
    worker_id: &WorkerId,
    args: Result<ReportProgressArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let round_number = match args.round_number {
        Some(round) => round,
        None => open_round(state, worker_id, &args.task_id)
            .await?
            .ok_or_else(|| "no open Round; claim the Task first".to_owned())?,
    };
    let document = ProgressFileDocument {
        progress: args.progress,
    };
    document
        .validate_steps()
        .map_err(|error| error.to_string())?;
    let now = now_ms();
    let request = ProgressReportRequest {
        observed_at_ms: args.observed_at_ms.unwrap_or(now),
        round_number,
        report: document,
    };
    request.validate().map_err(|error| error.to_string())?;
    let (receipt, event) = state
        .store
        .record_progress(worker_id.clone(), args.task_id, request, now)
        .await
        .map_err(store_error)?;
    publish(state, event.into_iter().collect());
    text(&receipt)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct ReportResultArgs {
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

async fn report_result(
    state: &HubState,
    worker_id: &WorkerId,
    args: Result<ReportResultArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let now = now_ms();
    if let Some(round) = args.round_number {
        let report = RoundResultReport {
            observed_at_ms: args.observed_at_ms.unwrap_or(now),
            text: if args.clear { None } else { args.text },
            usage: args.usage,
            tool_duration_ms: None,
            tool_call_count: None,
            tool_error_count: None,
        };
        let (receipt, events) = state
            .store
            .record_round_result(worker_id.clone(), args.task_id, round, report, now)
            .await
            .map_err(store_error)?;
        publish(state, events);
        return text(&receipt);
    }
    let text_value = if args.clear {
        None
    } else {
        let Some(content) = args.text else {
            return Err("text or clear is required for the Task Result".to_owned());
        };
        Some(content)
    };
    let request = ResultReportRequest {
        observed_at_ms: args.observed_at_ms.unwrap_or(now),
        text: Some(text_value),
    };
    request.validate().map_err(|error| error.to_string())?;
    let (receipt, event) = state
        .store
        .record_result(worker_id.clone(), args.task_id, request, now)
        .await
        .map_err(store_error)?;
    publish(state, event.into_iter().collect());
    text(&receipt)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct RegisterLinkArgs {
    task_id: TaskId,
    url: String,
    title: Option<String>,
}

async fn register_link(
    state: &HubState,
    worker_id: &WorkerId,
    args: Result<RegisterLinkArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let round = open_round(state, worker_id, &args.task_id).await?;
    let request = LinkRegistrationRequest {
        title: args.title,
        url: args.url,
        source_round_number: round,
    };
    request.validate().map_err(|error| error.to_string())?;
    let now = now_ms();
    let link_id = generate_link_id();
    let (receipt, events) = state
        .store
        .register_link(worker_id.clone(), args.task_id, link_id, request, now)
        .await
        .map_err(store_error)?;
    publish(state, events);
    text(&receipt)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "snake_case")]
struct SettleTaskArgs {
    task_id: TaskId,
    #[serde(alias = "status")]
    outcome: String,
    diagnostic: Option<String>,
    round_number: Option<u32>,
}

async fn settle_task(
    state: &HubState,
    worker_id: &WorkerId,
    args: Result<SettleTaskArgs, String>,
) -> Result<String, String> {
    let args = args?;
    let lifecycle = state
        .store
        .claim_lifecycle_state(worker_id.clone(), args.task_id.clone())
        .await
        .map_err(store_error)?;
    let duplicate_receipts = |seqs: Vec<u64>| -> Vec<LifecycleReceipt> {
        seqs.into_iter()
            .map(|seq| LifecycleReceipt {
                task_id: args.task_id.clone(),
                seq,
                duplicate: true,
            })
            .collect()
    };
    // A retry after a lost ACK must recover the already-settled state without applying the
    // lifecycle events a second time.
    match args.outcome.as_str() {
        "idle"
            if lifecycle.open_round.is_none()
                && lifecycle.seq > 0
                && lifecycle.latest_round_reason == Some(protocol::RoundEndReason::Idle)
                && matches!(
                    lifecycle.task_status,
                    Some(protocol::TaskStatus::Idle | protocol::TaskStatus::Closing)
                ) =>
        {
            let receipts = duplicate_receipts(vec![lifecycle.seq]);
            return text(&json!({
                "taskId": args.task_id,
                "outcome": args.outcome,
                "receipts": receipts,
            }));
        }
        "finished"
            if !lifecycle.active
                && lifecycle.seq > 0
                && lifecycle.task_status == Some(protocol::TaskStatus::Finished) =>
        {
            let settled_with_round = lifecycle.latest_round_ended_at_ms.is_some()
                && lifecycle.latest_round_ended_at_ms == lifecycle.released_at_ms;
            let count = if settled_with_round { 2 } else { 1 };
            let start = lifecycle.seq.saturating_sub(count - 1);
            let receipts = duplicate_receipts((start..=lifecycle.seq).collect());
            return text(&json!({
                "taskId": args.task_id,
                "outcome": args.outcome,
                "receipts": receipts,
            }));
        }
        "failed"
            if !lifecycle.active
                && lifecycle.seq >= 2
                && lifecycle.task_status == Some(protocol::TaskStatus::Failed) =>
        {
            let receipts = duplicate_receipts(vec![lifecycle.seq - 1, lifecycle.seq]);
            return text(&json!({
                "taskId": args.task_id,
                "outcome": args.outcome,
                "receipts": receipts,
            }));
        }
        _ => {}
    }
    if !lifecycle.active {
        return Err("the claim is not active".to_owned());
    }
    let open_round = args.round_number.or(lifecycle.open_round);
    let now = now_ms();
    let mut events_to_send = Vec::new();
    match args.outcome.as_str() {
        "idle" => {
            let round = open_round.ok_or_else(|| "no open Round to settle".to_owned())?;
            events_to_send.push(LifecycleEvent::Settle {
                round_number: round,
                reason: protocol::RoundEndReason::Idle,
            });
        }
        "finished" => {
            if let Some(round) = open_round {
                events_to_send.push(LifecycleEvent::Settle {
                    round_number: round,
                    reason: protocol::RoundEndReason::Idle,
                });
            }
            events_to_send.push(LifecycleEvent::Finish);
        }
        "failed" => {
            if open_round.is_none() && lifecycle.task_status == Some(protocol::TaskStatus::Failed) {
                // The terminating transition committed before its ACK was lost; only Finish
                // remains to release the claim.
                events_to_send.push(LifecycleEvent::Finish);
            } else if let Some(round) = open_round {
                events_to_send.push(LifecycleEvent::Settle {
                    round_number: round,
                    reason: protocol::RoundEndReason::Terminated,
                });
                events_to_send.push(LifecycleEvent::Finish);
            } else {
                events_to_send.push(LifecycleEvent::Terminated {
                    diagnostic: args
                        .diagnostic
                        .unwrap_or_else(|| "pull Worker reported failure".to_owned()),
                });
                events_to_send.push(LifecycleEvent::Finish);
            }
        }
        _ => return Err("outcome must be idle, finished, or failed".to_owned()),
    }
    let mut receipts: Vec<LifecycleReceipt> = Vec::new();
    for (offset, event) in events_to_send.into_iter().enumerate() {
        let seq = lifecycle.seq + 1 + offset as u64;
        let report = LifecycleReport {
            seq,
            observed_at_ms: now,
            event,
        };
        let (receipt, events) = state
            .store
            .report_lifecycle(worker_id.clone(), args.task_id.clone(), report, now)
            .await
            .map_err(store_error)?;
        publish(state, events);
        receipts.push(receipt);
    }
    crate::wakeup::request_wakeup(state);
    text(&json!({
        "taskId": args.task_id,
        "outcome": args.outcome,
        "receipts": receipts,
    }))
}
