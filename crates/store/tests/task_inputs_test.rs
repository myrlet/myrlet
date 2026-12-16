//! Durable Task input store semantics: pending persistence, afterRound gating, batch
//! assignment recovery identity, concurrent drain assignment, delivery correlation, and
//! settlement when the target Round ends.

use protocol::{LifecycleEvent, LifecycleReport, TaskInputStatus};
use store::access::Coordinator;
use store::HubStore;

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, manual_definition, submit};
use common::worker::enrolled;
use common::T0;

async fn running_manual_task(
    store: &HubStore,
) -> (protocol::WorkerId, Coordinator, protocol::TaskId) {
    let (worker_id, credential) = enrolled(store).await;
    let task_id = submit(store, "manual-task", manual_definition("Inputs")).await;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker_id.clone(),
            task_id.clone(),
            LifecycleReport {
                seq: 1,
                observed_at_ms: T0,
                event: LifecycleEvent::Begin {
                    round_number: 1,
                    request_id: None,
                },
            },
            T0,
        )
        .await
        .unwrap();
    let coordinator = Coordinator::worker(worker_id.clone(), &credential);
    (worker_id, coordinator, task_id)
}

#[tokio::test]
async fn concurrent_drains_reuse_one_batch_identity_and_recovery_reuses_it_too() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, coordinator, task_id) = running_manual_task(&store).await;

    for (index, request_id) in ["req_a", "req_b"].into_iter().enumerate() {
        store
            .submit_task_input(
                task_id.clone(),
                protocol::SubmitTaskInputRequest {
                    request_id: request_id.into(),
                    message: format!("message {index}"),
                    after_round: None,
                    source_task_id: None,
                },
                coordinator.clone(),
                T0 + 10,
            )
            .await
            .unwrap();
    }

    // Two concurrent drain attempts must agree on one stable batch identity and membership.
    let (first, second) = tokio::join!(
        store.assign_task_input_batch(task_id.clone(), T0 + 20),
        store.assign_task_input_batch(task_id.clone(), T0 + 20),
    );
    let first = first.unwrap().expect("a pending batch");
    let second = second.unwrap().expect("a pending batch");
    assert_eq!(first.batch_id, second.batch_id);
    assert_eq!(first.batch_id, first.inputs[0].request_id);
    assert_eq!(first.inputs.len(), 2);
    assert_eq!(second.inputs.len(), 2);
    let first_ids: Vec<_> = first.inputs.iter().map(|input| input.id.clone()).collect();
    let second_ids: Vec<_> = second.inputs.iter().map(|input| input.id.clone()).collect();
    assert_eq!(first_ids, second_ids);

    // Crash recovery after assignment sees the same identity and exact membership.
    let recovered = store
        .assign_task_input_batch(task_id.clone(), T0 + 30)
        .await
        .unwrap()
        .expect("assigned pending batch is reused");
    assert_eq!(recovered.batch_id, first.batch_id);
    assert_eq!(
        recovered
            .inputs
            .iter()
            .map(|input| input.id.clone())
            .collect::<Vec<_>>(),
        first_ids
    );

    // Acceptance marks the batch delivered with its correlated target Round, and Round
    // settlement settles exactly those delivered rows.
    store
        .mark_task_input_batch_delivered(task_id.clone(), first.batch_id.clone(), Some(1), T0 + 40)
        .await
        .unwrap();
    let listed = store
        .list_task_inputs(task_id.clone(), Coordinator::Admin, None)
        .await
        .unwrap();
    assert!(listed
        .inputs
        .iter()
        .all(|input| input.status == TaskInputStatus::Delivered
            && input.target_round_number == Some(1)));
    store
        .report_lifecycle(
            worker_id,
            task_id.clone(),
            LifecycleReport {
                seq: 2,
                observed_at_ms: T0 + 50,
                event: LifecycleEvent::Settle {
                    round_number: 1,
                    reason: protocol::RoundEndReason::Idle,
                },
            },
            T0 + 50,
        )
        .await
        .unwrap();
    let settled = store
        .list_task_inputs(task_id.clone(), Coordinator::Admin, None)
        .await
        .unwrap();
    assert!(settled
        .inputs
        .iter()
        .all(|input| input.status == TaskInputStatus::Settled && input.settled_at_ms.is_some()));
}

#[tokio::test]
async fn after_round_gates_delivery_until_the_target_round_is_reached() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, coordinator, task_id) = running_manual_task(&store).await;

    store
        .submit_task_input(
            task_id.clone(),
            protocol::SubmitTaskInputRequest {
                request_id: "req_future".into(),
                message: "after two".into(),
                after_round: Some(2),
                source_task_id: None,
            },
            coordinator.clone(),
            T0 + 10,
        )
        .await
        .unwrap();
    assert!(
        store
            .assign_task_input_batch(task_id.clone(), T0 + 20)
            .await
            .unwrap()
            .is_none(),
        "afterRound 2 is not eligible while only Round 1 exists"
    );

    // Settle Round 1 to idle and begin Round 2 from Idle (manual policy).
    store
        .report_lifecycle(
            worker_id.clone(),
            task_id.clone(),
            LifecycleReport {
                seq: 2,
                observed_at_ms: T0 + 30,
                event: LifecycleEvent::Settle {
                    round_number: 1,
                    reason: protocol::RoundEndReason::Idle,
                },
            },
            T0 + 30,
        )
        .await
        .unwrap();
    store
        .report_lifecycle(
            worker_id.clone(),
            task_id.clone(),
            LifecycleReport {
                seq: 3,
                observed_at_ms: T0 + 40,
                event: LifecycleEvent::Begin {
                    round_number: 2,
                    request_id: Some("opener".into()),
                },
            },
            T0 + 40,
        )
        .await
        .unwrap();
    let batch = store
        .assign_task_input_batch(task_id.clone(), T0 + 50)
        .await
        .unwrap()
        .expect("afterRound 2 is eligible in/after Round 2");
    assert_eq!(batch.inputs.len(), 1);
    assert_eq!(batch.current_round, Some(2));
    assert_eq!(batch.inputs[0].after_round, Some(2));
}
