//! Worker-execution MCP tools: claim, progress, result, link, and ordered lifecycle settle
//! executed in-process for an authenticated Worker credential.

use protocol::{
    generate_link_id, parse_arguments, ClaimTaskArgs, ClaimTaskResponse, LifecycleEvent,
    LifecycleReceipt, LifecycleReport, LinkRegistrationRequest, McpTool, ProgressFileDocument,
    ProgressReportRequest, RegisterLinkArgs, ReportProgressArgs, ReportResultArgs,
    ResultReportRequest, RoundResultReport, SettleOutcomeKind, SettleTaskArgs, TaskId, WorkerId,
};
use serde_json::{json, Value};
use store::access::WorkerProof;

use super::{api, argument_object, store_error, text, CallError};

use crate::http::reports::report_lifecycle_op;
use crate::state::{now_ms, HubState};

fn publish_receipt<T: serde::Serialize>(
    state: &HubState,
    (receipt, events): (T, impl IntoIterator<Item = protocol::HubEventEnvelope>),
) -> Result<String, String> {
    state.publish_events(events);
    text(&receipt)
}

fn publish(
    state: &HubState,
    events: Vec<protocol::HubEventEnvelope>,
    notifications: Vec<protocol::EventOccurrence>,
) {
    state.publish_events(events);
    for occurrence in notifications {
        state.notify(occurrence);
    }
}

pub(crate) async fn call(
    state: &HubState,
    worker_id: &WorkerId,
    credential: &str,
    name: &str,
    arguments: Option<Value>,
) -> Result<String, CallError> {
    let arguments = argument_object(arguments)?;
    let tool = McpTool::parse(name).ok_or_else(|| CallError::UnknownTool(name.to_owned()))?;
    if !tool.worker_only() {
        return Err(CallError::UnknownTool(name.to_owned()));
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
    let result = match tool {
        McpTool::ClaimTask => claim_task(state, worker_id, parse_arguments(arguments)).await,
        McpTool::ReportProgress => {
            report_progress(state, worker_id, parse_arguments(arguments)).await
        }
        McpTool::ReportResult => report_result(state, worker_id, parse_arguments(arguments)).await,
        McpTool::RegisterLink => register_link(state, worker_id, parse_arguments(arguments)).await,
        McpTool::SettleTask => settle_task(state, worker_id, parse_arguments(arguments)).await,
        _ => return Err(CallError::UnknownTool(name.to_owned())),
    };
    drop(fence);
    result.map_err(CallError::Failed)
}

async fn claim_task(
    state: &HubState,
    worker_id: &WorkerId,
    args: Result<ClaimTaskArgs, String>,
) -> Result<String, String> {
    let request = args?.into_request()?;
    let now = now_ms();
    let claimed = match request.explicit() {
        Some(claim) => Some(
            crate::http::workers::claim_explicit(state, worker_id.clone(), claim, now)
                .await
                .map_err(store_error)?,
        ),
        None => crate::http::workers::claim_next(state, worker_id.clone(), request.next(), now)
            .await
            .map_err(api)?,
    };
    let Some((response, event)) = claimed else {
        return text(&Option::<ClaimTaskResponse>::None);
    };
    state.publish_events(event);
    // Only a fresh claim opens Round 1. A replayed claim that already advanced through
    // Begin must return the committed response without submitting a duplicate report.
    let lifecycle = state
        .store
        .claim_lifecycle_state(worker_id.clone(), response.task_id.clone())
        .await
        .map_err(store_error)?;
    if lifecycle.seq == 0 && lifecycle.task_status == protocol::TaskStatus::Starting {
        let now = now_ms();
        let report = LifecycleReport {
            seq: 1,
            observed_at_ms: now,
            event: LifecycleEvent::Begin {
                round_number: 1,
                request_id: None,
            },
        };
        let (_, events, notifications) = report_lifecycle_op(
            state.store.clone(),
            state,
            worker_id.clone(),
            response.task_id.clone(),
            report,
            now,
        )
        .await
        .map_err(api)?;
        publish(state, events, notifications);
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
    let commit = state
        .store
        .record_progress(worker_id.clone(), args.task_id, request, now)
        .await
        .map_err(store_error)?;
    publish_receipt(state, commit)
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
        let commit = state
            .store
            .record_round_result(worker_id.clone(), args.task_id, round, report, now)
            .await
            .map_err(store_error)?;
        return publish_receipt(state, commit);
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
    let commit = state
        .store
        .record_result(worker_id.clone(), args.task_id, request, now)
        .await
        .map_err(store_error)?;
    publish_receipt(state, commit)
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
    let commit = state
        .store
        .register_link(worker_id.clone(), args.task_id, link_id, request, now)
        .await
        .map_err(store_error)?;
    publish_receipt(state, commit)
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
    let response = |receipts: Vec<LifecycleReceipt>| {
        text(&json!({
            "taskId": args.task_id,
            "outcome": args.outcome,
            "receipts": receipts,
        }))
    };
    // A retry after a lost ACK must recover the already-settled state without applying the
    // lifecycle events a second time.
    let duplicate_start = match args.outcome.as_str() {
        "idle"
            if lifecycle.open_round.is_none()
                && lifecycle.seq > 0
                && lifecycle.latest_round_reason == Some(protocol::RoundEndReason::Idle)
                && matches!(
                    lifecycle.task_status,
                    protocol::TaskStatus::Idle | protocol::TaskStatus::Closing
                ) =>
        {
            Some(lifecycle.seq)
        }
        "finished"
            if !lifecycle.active
                && lifecycle.seq > 0
                && lifecycle.task_status == protocol::TaskStatus::Finished =>
        {
            let settled_with_round = lifecycle.latest_round_ended_at_ms.is_some()
                && lifecycle.latest_round_ended_at_ms == lifecycle.released_at_ms;
            let count = if settled_with_round { 2 } else { 1 };
            Some(lifecycle.seq.saturating_sub(count - 1))
        }
        "failed"
            if !lifecycle.active
                && lifecycle.seq >= 2
                && lifecycle.task_status == protocol::TaskStatus::Failed =>
        {
            Some(lifecycle.seq - 1)
        }
        _ => None,
    };
    if let Some(start) = duplicate_start {
        let receipts = (start..=lifecycle.seq)
            .map(|seq| LifecycleReceipt {
                task_id: args.task_id.clone(),
                seq,
                duplicate: true,
            })
            .collect();
        return response(receipts);
    }
    if !lifecycle.active {
        return Err("the claim is not active".to_owned());
    }
    let outcome = SettleOutcomeKind::parse(&args.outcome)
        .ok_or_else(|| "outcome must be idle, finished, or failed".to_owned())?;
    let open_round = args.round_number.or(lifecycle.open_round);
    let events_to_send = protocol::settle_lifecycle_events(
        outcome,
        open_round,
        Some(lifecycle.task_status),
        args.diagnostic,
    )
    .map_err(str::to_owned)?;
    let now = now_ms();
    let mut receipts: Vec<LifecycleReceipt> = Vec::new();
    for (offset, event) in events_to_send.into_iter().enumerate() {
        let seq = lifecycle.seq + 1 + offset as u64;
        let report = LifecycleReport {
            seq,
            observed_at_ms: now,
            event,
        };
        let (receipt, events, notifications) = report_lifecycle_op(
            state.store.clone(),
            state,
            worker_id.clone(),
            args.task_id.clone(),
            report,
            now,
        )
        .await
        .map_err(api)?;
        publish(state, events, notifications);
        receipts.push(receipt);
    }
    crate::wakeup::request_wakeup(state);
    response(receipts)
}
