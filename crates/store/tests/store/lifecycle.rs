//! Ordered lifecycle reports, Round boundaries, protected claims, and canonical output.

mod claims;
mod dependencies;
mod draining;
mod reports;
mod rounds;
mod termination;
mod zero_round_termination;

use crate::support::*;

fn begin(seq: u64, round_number: u32, request_id: Option<&str>, now_ms: i64) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Begin {
            round_number,
            request_id: request_id.map(str::to_owned),
        },
    )
}

fn rejected(seq: u64, request_id: Option<&str>, now_ms: i64) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Rejected {
            request_id: request_id.map(str::to_owned),
        },
    )
}

fn closing(seq: u64, now_ms: i64) -> LifecycleReport {
    report(seq, now_ms, LifecycleEvent::Closing)
}

fn settle_event(
    seq: u64,
    round_number: u32,
    reason: RoundEndReason,
    now_ms: i64,
) -> LifecycleReport {
    report(
        seq,
        now_ms,
        LifecycleEvent::Settle {
            round_number,
            reason,
        },
    )
}

/// Accept a report when the Hub receives it at the Worker's observation time.
async fn accept_report(store: &HubStore, id: &TaskId, report: LifecycleReport) {
    let received_at_ms = report.observed_at_ms;
    store
        .report_lifecycle(worker(), id.clone(), report, received_at_ms)
        .await
        .unwrap();
}

async fn running(store: &HubStore, key: &str) -> TaskId {
    let record = submit(store, key, manual_definition(key)).await;
    store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    accept_report(store, &record.id, begin_first(T0)).await;
    record.id
}

async fn enrolled_store() -> HubStore {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    store
}
