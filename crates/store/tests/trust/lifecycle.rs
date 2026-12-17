//! A committed claim survives a later reconnect and inventory change: the Slot, Executor
//! kind, and reporting path stay those the Task was claimed with.

use std::collections::HashSet;

use protocol::{LifecycleEvent, LifecycleReport, ProgressReportRequest, ResultReportRequest};
use store::HubStore;

use super::helpers::{
    approve, claim, connect, definition, inventory, list_capability, pair, worker, T0,
};

fn progress(observed_at_ms: i64, text: &str) -> ProgressReportRequest {
    serde_json::from_value(serde_json::json!({
        "observedAtMs": observed_at_ms,
        "roundNumber": 1,
        "progress": [{ "index": 1, "title": text, "status": "running", "estimateMin": 1 }],
    }))
    .unwrap()
}

fn begin(now_ms: i64) -> LifecycleReport {
    LifecycleReport {
        seq: 1,
        observed_at_ms: now_ms,
        event: LifecycleEvent::Begin {
            round_number: 1,
            request_id: None,
        },
    }
}

fn result(observed_at_ms: i64, text: &str) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": text }))
        .unwrap()
}

#[tokio::test]
async fn an_in_flight_claim_survives_a_later_inventory_change() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    pair(&store).await;
    connect(&store, inventory(&["shell"])).await;
    approve(&store).await;

    let (first, _, _) = store
        .create_task(
            "committed".into(),
            definition("shell"),
            store::access::Coordinator::Admin,
            T0,
        )
        .await
        .unwrap();
    let (committed, _) = store
        .claim_task(worker(), claim(&first.id), T0)
        .await
        .unwrap();
    assert_eq!(committed.slot_id.as_str(), "slot-1");
    store
        .report_lifecycle(worker(), first.id.clone(), begin(T0), T0)
        .await
        .unwrap();

    // The Worker reconnects with a new inventory; the committed claim is untouched.
    connect(&store, inventory(&["shell"])).await;
    store
        .record_progress(
            worker(),
            first.id.clone(),
            progress(1, "still reporting"),
            T0,
        )
        .await
        .unwrap();
    store
        .record_result(worker(), first.id.clone(), result(2, "# Findings"), T0)
        .await
        .unwrap();

    let view = store.get_task(first.id).await.unwrap();
    assert_eq!(view.claimed_worker_id, Some(worker()));
    assert_eq!(view.slot_id.as_ref().unwrap().as_str(), "slot-1");
    assert_eq!(
        view.deliverable
            .result
            .as_ref()
            .map(|r| r.markdown.as_str()),
        Some("# Findings")
    );
}

#[tokio::test]
async fn executor_model_lists_round_trip_through_worker_reads() {
    let store = HubStore::open_in_memory().unwrap();
    pair(&store).await;
    let reported: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 2,
        "capabilities": [],
        "executors": [
            {"kind": "claude", "models": ["claude-sonnet-5-5", "claude-opus-5-5"]},
            {"kind": "codex", "models": []},
        ],
    }))
    .unwrap();
    connect(&store, reported).await;

    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    let inventory = snapshot[0].inventory.as_ref().unwrap();
    assert_eq!(inventory.executors[0].kind.as_str(), "claude");
    assert_eq!(
        inventory.executors[0].models,
        ["claude-sonnet-5-5", "claude-opus-5-5"]
    );
    assert_eq!(inventory.executors[1].kind.as_str(), "codex");
    assert!(inventory.executors[1].models.is_empty());

    let detail = store
        .worker_detail(
            worker(),
            HashSet::new(),
            Default::default(),
            store::access::WorkerView::Admin,
            10,
        )
        .await
        .unwrap();
    let inventory = detail.worker.inventory.as_ref().unwrap();
    assert_eq!(
        inventory.executors[0].models,
        ["claude-sonnet-5-5", "claude-opus-5-5"]
    );
    assert_eq!(inventory.executors[1].kind.as_str(), "codex");
}

#[tokio::test]
async fn unknown_reported_capabilities_are_derived_and_never_stored() {
    let store = HubStore::open_in_memory().unwrap();
    list_capability(&store, "shell").await;
    pair(&store).await;
    // The Worker reports one listed and one unlisted name; the Hub accepts the report.
    let reported: protocol::WorkerInventory = serde_json::from_value(serde_json::json!({
        "slots": 1,
        "capabilities": ["shell", "gone"],
        "executors": [{"kind": "claude", "models": []}],
    }))
    .unwrap();
    connect(&store, reported).await;
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    assert_eq!(snapshot[0].unknown_capabilities, vec!["gone".to_string()]);

    // Removing the listed name does not edit the stored report; it just moves to unknown.
    store.remove_capability("shell".into(), T0).await.unwrap();
    let snapshot = store
        .list_workers(HashSet::new(), Default::default())
        .await
        .unwrap();
    // Preserve the reported order rather than reordering the derived list.
    assert_eq!(
        snapshot[0].unknown_capabilities,
        vec!["shell".to_string(), "gone".to_string()]
    );
    assert_eq!(
        snapshot[0].inventory.as_ref().unwrap().capabilities,
        vec!["shell".to_string(), "gone".to_string()]
    );
}
