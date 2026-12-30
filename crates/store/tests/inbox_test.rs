//! Shared Inbox semantics: originating-Task sender authority, sender attribution, Admin and
//! Owner-tier shared reads, the Admin-only read marker, explicit decisions, one durable
//! answer, withdrawal, replay, bounded discovery, invalidations, and persistence.

use std::sync::Arc;

use protocol::{
    inbox_answer_request_id, AnswerMessageRequest, ControlOperation, ControlOutcome,
    CreateMessageRequest, InboxChoice, InboxDecision, InboxResponder, PermissionTier,
    PutSpaceGrantRequest, SpaceAccessLevel, SpaceId, TaskControlReply, TaskId,
    UpdateMessageRequest, WorkerId,
};
use store::access::Coordinator;
use store::inbox::AnswerPreparation;
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, claim_slot, definition, submit};
use common::worker::{enrolled, inventory, owner, pair_as};
use common::T0;

const KEY: &str = "inbox-key";

fn create(markdown: &str, task_id: TaskId) -> CreateMessageRequest {
    CreateMessageRequest {
        markdown: markdown.to_owned(),
        task_id,
        decision: None,
    }
}

fn decide(markdown: &str, task_id: TaskId, choices: &[(&str, &str)]) -> CreateMessageRequest {
    CreateMessageRequest {
        markdown: markdown.to_owned(),
        task_id,
        decision: Some(InboxDecision {
            choices: choices
                .iter()
                .map(|(id, label)| InboxChoice {
                    id: (*id).to_owned(),
                    label: (*label).to_owned(),
                })
                .collect(),
        }),
    }
}

fn choice(id: &str) -> AnswerMessageRequest {
    AnswerMessageRequest {
        choice_id: Some(id.to_owned()),
        text: None,
    }
}

fn free_text(text: &str) -> AnswerMessageRequest {
    AnswerMessageRequest {
        choice_id: None,
        text: Some(text.to_owned()),
    }
}

fn append_reply(task_id: TaskId, message_id: &str, outcome: ControlOutcome) -> TaskControlReply {
    TaskControlReply {
        task_id,
        request_id: inbox_answer_request_id(message_id),
        operation: ControlOperation::Append,
        outcome,
        reason: None,
        round_number: None,
        starts_round: false,
    }
}

async fn claimed_task(store: &HubStore, worker_id: &WorkerId) -> protocol::TaskId {
    let key = format!("task-{}", WorkerId::generate());
    let task_id = submit(store, &key, definition("Verify")).await;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0)
        .await
        .expect("claim");
    task_id
}

async fn answer(
    store: &HubStore,
    key: &str,
    caller: Coordinator,
    message_id: &str,
    task_id: TaskId,
    request: AnswerMessageRequest,
) -> Result<(protocol::InboxMessage, bool), StoreError> {
    match store
        .inbox_answer_preflight(
            key.to_owned(),
            caller.clone(),
            message_id.to_owned(),
            request.clone(),
        )
        .await?
    {
        AnswerPreparation::Replay(message) => Ok((message, true)),
        AnswerPreparation::Ready(ready) => {
            let (message, _, replay) = store
                .inbox_answer_record(
                    key.to_owned(),
                    store::inbox::AnswerCommit {
                        caller_scope: caller.idempotency_caller().to_owned(),
                        responder: ready.responder,
                    },
                    message_id.to_owned(),
                    request,
                    append_reply(task_id, message_id, ControlOutcome::Accepted),
                    T0 + 10,
                )
                .await?;
            Ok((message, replay))
        }
    }
}

#[tokio::test]
async fn a_worker_sender_requires_its_own_claimed_task() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let caller = Coordinator::worker(worker_id.clone(), &credential);

    let unclaimed = submit(&store, "unclaimed", definition("Unclaimed")).await;
    assert!(matches!(
        store
            .inbox_create(
                "k2".into(),
                caller.clone(),
                create("unclaimed", unclaimed),
                T0
            )
            .await,
        Err(StoreError::NotFound)
    ));

    let task_id = claimed_task(&store, &worker_id).await;
    let (message, event, replay) = store
        .inbox_create(
            KEY.into(),
            caller.clone(),
            create("claimed", task_id.clone()),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(message.sender_worker_id, worker_id);
    assert_eq!(message.task_id, task_id);
    assert_eq!(message.read_at_ms, None);
    assert!(message.decision.is_none());
    assert!(message.answer.is_none());
    assert_eq!(event.expect("invalidation").kind, "inbox.changed");

    let (again, event, replay) = store
        .inbox_create(
            KEY.into(),
            caller.clone(),
            create("claimed", message.task_id.clone()),
            T0,
        )
        .await
        .unwrap();
    assert!(replay);
    assert!(event.is_none());
    assert_eq!(again.id, message.id);
    assert_eq!(again.sender_worker_id, message.sender_worker_id);
    assert_eq!(again.task_id, message.task_id);

    // The same key with different content is a conflict, not a silent overwrite.
    assert!(matches!(
        store
            .inbox_create(
                KEY.into(),
                caller,
                create("different", message.task_id.clone()),
                T0
            )
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
}

#[tokio::test]
async fn two_tasks_on_one_worker_keep_distinct_task_senders_and_worker_attribution() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let mut two_slots = inventory(&[]);
    two_slots.slots = 2;
    store
        .record_inventory(worker_id.clone(), two_slots, T0)
        .await
        .unwrap();
    let caller = Coordinator::worker(worker_id.clone(), &credential);
    let admin_reader = Coordinator::admin();

    let first_task = claimed_task(&store, &worker_id).await;
    let second_task = submit(&store, "second-task", definition("Second")).await;
    store
        .claim_task(worker_id.clone(), claim_slot(&second_task, "slot-2"), T0)
        .await
        .expect("claim second");

    let (first, _, _) = store
        .inbox_create(
            "first".into(),
            caller.clone(),
            create("from first", first_task.clone()),
            T0,
        )
        .await
        .unwrap();
    let (second, _, _) = store
        .inbox_create(
            "second".into(),
            caller.clone(),
            create("from second", second_task.clone()),
            T0 + 1,
        )
        .await
        .unwrap();

    assert_ne!(first.task_id, second.task_id);
    assert_eq!(first.sender_worker_id, worker_id);
    assert_eq!(second.sender_worker_id, worker_id);

    let first_read = store
        .inbox_get(admin_reader.clone(), first.id.clone())
        .await
        .unwrap();
    let second_read = store
        .inbox_get(admin_reader.clone(), second.id.clone())
        .await
        .unwrap();
    assert_eq!(
        (first_read.sender_worker_id, first_read.task_id),
        (worker_id.clone(), first_task)
    );
    assert_eq!(
        (second_read.sender_worker_id, second_read.task_id),
        (worker_id, second_task)
    );

    let page = store.inbox_list(admin_reader, 20, None).await.unwrap();
    assert_eq!(page.messages.len(), 2);
    assert_eq!(page.messages[0].id, second.id);
    assert_eq!(page.messages[1].id, first.id);
    assert_eq!(
        page.messages[0].sender_worker_id,
        page.messages[1].sender_worker_id
    );
    assert_ne!(page.messages[0].task_id, page.messages[1].task_id);
}

#[tokio::test]
async fn admin_and_owner_read_shared_inbox_while_worker_tier_cannot() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, owner_credential) = owner(&store).await;
    let owner_caller = Coordinator::worker(owner_id.clone(), &owner_credential);

    // Owner-tier read access does not authorize sending for a Task it did not claim.
    let readable = submit(&store, "owner-task", definition("Any")).await;
    assert!(matches!(
        store
            .inbox_create(
                "o1".into(),
                owner_caller.clone(),
                create("unclaimed task", readable.clone()),
                T0
            )
            .await,
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        store
            .inbox_create(
                "o3".into(),
                owner_caller.clone(),
                create(
                    "missing",
                    protocol::TaskId::new("ABCDEFGHJKMNPQRS").unwrap()
                ),
                T0
            )
            .await,
        Err(StoreError::NotFound)
    ));

    store
        .claim_task(owner_id.clone(), claim(&readable), T0)
        .await
        .expect("owner claims task");
    let (owner_message, _, _) = store
        .inbox_create(
            "o".into(),
            owner_caller.clone(),
            create("owner note", readable),
            T0,
        )
        .await
        .unwrap();

    let (worker_id, worker_credential) = enrolled(&store).await;
    let worker_task = claimed_task(&store, &worker_id).await;
    let worker_caller = Coordinator::worker(worker_id.clone(), &worker_credential);
    let (worker_message, _, _) = store
        .inbox_create(
            "w".into(),
            worker_caller.clone(),
            create("worker note", worker_task),
            T0 + 1,
        )
        .await
        .unwrap();

    // Another Owner can read both messages; ordinary Worker-tier cannot read the Inbox.
    let (other_owner_id, other_owner_credential) = owner(&store).await;
    let other_owner = Coordinator::worker(other_owner_id, &other_owner_credential);
    let page = store
        .inbox_list(other_owner.clone(), 20, None)
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 2);
    for id in [&owner_message.id, &worker_message.id] {
        assert_eq!(
            store
                .inbox_get(other_owner.clone(), id.clone())
                .await
                .unwrap()
                .id,
            *id
        );
    }
    assert!(matches!(
        store
            .inbox_get(other_owner, worker_message.id.clone())
            .await
            .map(|_| ()),
        Ok(())
    ));
    assert!(matches!(
        store.inbox_list(worker_caller.clone(), 20, None).await,
        Err(StoreError::OwnerTierRequired)
    ));
    assert!(matches!(
        store
            .inbox_get(worker_caller.clone(), worker_message.id.clone())
            .await,
        Err(StoreError::OwnerTierRequired)
    ));
    assert!(matches!(
        store.inbox_summary(worker_caller, 20, None).await,
        Err(StoreError::OwnerTierRequired)
    ));

    // Admin reads every message regardless of sender or Task reference.
    let page = store
        .inbox_list(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 2);
    assert_eq!(page.messages[0].id, worker_message.id);
    assert_eq!(page.messages[1].id, owner_message.id);
    assert_eq!(page.messages[1].sender_worker_id, owner_id);
    assert!(page.next_cursor.is_none());
}

#[tokio::test]
async fn admin_alone_manages_the_shared_marker_and_never_writes_content() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, credential) = owner(&store).await;
    let task_id = claimed_task(&store, &owner_id).await;
    let caller = Coordinator::worker(owner_id.clone(), &credential);
    let (message, _, _) = store
        .inbox_create(
            "m".into(),
            caller.clone(),
            create("note", task_id.clone()),
            T0,
        )
        .await
        .unwrap();

    assert!(matches!(
        store
            .inbox_create(
                "admin".into(),
                Coordinator::admin(),
                create("admin cannot send", task_id),
                T0
            )
            .await,
        Err(StoreError::Forbidden)
    ));
    assert!(matches!(
        store
            .inbox_update(
                "worker-read".into(),
                caller.clone(),
                message.id.clone(),
                UpdateMessageRequest::Read(true),
                T0
            )
            .await,
        Err(StoreError::Forbidden)
    ));
    // A missing ID gets the same refusal before row lookup, so the status code cannot reveal
    // whether a shared message exists.
    assert!(matches!(
        store
            .inbox_update(
                "worker-read-missing".into(),
                caller,
                "msg_00000000000000000000000000000000".into(),
                UpdateMessageRequest::Read(true),
                T0
            )
            .await,
        Err(StoreError::Forbidden)
    ));

    let (marked, event, replay) = store
        .inbox_update(
            "mark".into(),
            Coordinator::admin(),
            message.id.clone(),
            UpdateMessageRequest::Read(true),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(marked.read_at_ms, Some(T0 + 1));
    assert_eq!(event.expect("marker change").kind, "inbox.changed");

    // Repeating the same marker read is idempotent and publishes nothing new.
    let (same, event, _) = store
        .inbox_update(
            "mark".into(),
            Coordinator::admin(),
            message.id.clone(),
            UpdateMessageRequest::Read(true),
            T0 + 2,
        )
        .await
        .unwrap();
    assert_eq!(same.read_at_ms, Some(T0 + 1));
    assert!(event.is_none());

    // Content is immutable: no PATCH can replace or append Markdown.
    for raw in [r#"{"markdown":"x"}"#, r#"{"append":"x"}"#] {
        assert!(serde_json::from_str::<UpdateMessageRequest>(raw).is_err());
    }
}

#[tokio::test]
async fn decisions_are_answered_once_with_attribution_and_forward_outcome() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, credential) = owner(&store).await;
    let task_id = claimed_task(&store, &owner_id).await;
    let sender = Coordinator::worker(owner_id.clone(), &credential);
    let (message, _, _) = store
        .inbox_create(
            "d".into(),
            sender,
            decide(
                "Which build?",
                task_id.clone(),
                &[("publish", "Publish now"), ("wait", "Wait until tomorrow")],
            ),
            T0,
        )
        .await
        .unwrap();
    assert!(message.is_decision_pending());
    assert_eq!(message.decision.as_ref().unwrap().choices.len(), 2);

    // A notice is not answerable and has no pending decision.
    let (notice, _, _) = store
        .inbox_create(
            "n".into(),
            Coordinator::worker(owner_id.clone(), &credential),
            create("FYI", task_id.clone()),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(matches!(
        store
            .inbox_answer_preflight(
                "notice-answer".into(),
                Coordinator::admin(),
                notice.id.clone(),
                free_text("ok"),
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));

    // Unsupported choices fail before any Answer record exists.
    assert!(matches!(
        store
            .inbox_answer_preflight(
                "bad".into(),
                Coordinator::admin(),
                message.id.clone(),
                choice("other"),
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));

    let (answered, replay) = answer(
        &store,
        "a1",
        Coordinator::admin(),
        &message.id,
        task_id.clone(),
        choice("publish"),
    )
    .await
    .unwrap();
    assert!(!replay);
    let record = answered.answer.as_ref().expect("durable answer");
    assert_eq!(record.choice_id.as_deref(), Some("publish"));
    assert_eq!(record.text, None);
    assert_eq!(record.answered_by, InboxResponder::Admin);
    assert_eq!(record.append_result.outcome, ControlOutcome::Accepted);
    assert_eq!(
        record.append_result.request_id,
        inbox_answer_request_id(&message.id)
    );
    assert!(!answered.is_decision_pending());

    // The same key and body replays the original message without changing the answer.
    let (replayed, replay) = answer(
        &store,
        "a1",
        Coordinator::admin(),
        &message.id,
        task_id.clone(),
        choice("publish"),
    )
    .await
    .unwrap();
    assert!(replay);
    assert_eq!(replayed, answered);

    // A conflicting second answer or a new key cannot silently overwrite it.
    assert!(matches!(
        answer(
            &store,
            "a2",
            Coordinator::admin(),
            &message.id,
            task_id.clone(),
            choice("wait"),
        )
        .await,
        Err(StoreError::InboxAlreadyAnswered)
    ));
    assert!(matches!(
        store
            .inbox_answer_preflight(
                "a1".into(),
                Coordinator::admin(),
                message.id.clone(),
                free_text("different body"),
            )
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
}

#[tokio::test]
async fn owner_answers_preserve_worker_attribution_and_independent_questions() {
    let store = HubStore::open_in_memory().unwrap();
    let (sender_id, sender_credential) = owner(&store).await;
    let task_id = claimed_task(&store, &sender_id).await;
    let sender = Coordinator::worker(sender_id, &sender_credential);
    let first = store
        .inbox_create(
            "q1".into(),
            sender.clone(),
            decide("First?", task_id.clone(), &[("yes", "Yes")]),
            T0,
        )
        .await
        .unwrap()
        .0;
    let second = store
        .inbox_create(
            "q2".into(),
            sender,
            decide("Second?", task_id.clone(), &[]),
            T0 + 1,
        )
        .await
        .unwrap()
        .0;

    let (owner_id, owner_credential) = owner(&store).await;
    let owner_caller = Coordinator::worker(owner_id.clone(), &owner_credential);
    let (answered_first, _) = answer(
        &store,
        "r1",
        owner_caller.clone(),
        &first.id,
        task_id.clone(),
        choice("yes"),
    )
    .await
    .unwrap();
    assert_eq!(
        answered_first.answer.as_ref().unwrap().answered_by,
        InboxResponder::Worker {
            worker_id: owner_id.clone()
        }
    );

    // Answering one question leaves the other independently pending.
    let still_pending = store
        .inbox_get(Coordinator::admin(), second.id.clone())
        .await
        .unwrap();
    assert!(still_pending.is_decision_pending());
    let (answered_second, _) = answer(
        &store,
        "r2",
        owner_caller,
        &second.id,
        task_id,
        free_text("Send it to staging first"),
    )
    .await
    .unwrap();
    let record = answered_second.answer.as_ref().unwrap();
    assert_eq!(record.choice_id, None);
    assert_eq!(record.text.as_deref(), Some("Send it to staging first"));
    assert!(!answered_second.is_decision_pending());
}

#[tokio::test]
async fn withdrawal_retires_only_the_senders_unanswered_request() {
    let store = HubStore::open_in_memory().unwrap();
    let (sender_id, sender_credential) = enrolled(&store).await;
    let task_id = claimed_task(&store, &sender_id).await;
    let sender = Coordinator::worker(sender_id, &sender_credential);
    let (message, _, _) = store
        .inbox_create(
            "w".into(),
            sender.clone(),
            decide("Still needed?", task_id.clone(), &[]),
            T0,
        )
        .await
        .unwrap();
    let (notice, _, _) = store
        .inbox_create(
            "n".into(),
            sender.clone(),
            create("FYI", task_id.clone()),
            T0 + 1,
        )
        .await
        .unwrap();

    // Notice cannot be withdrawn; Admin and another Worker cannot withdraw the sender's request.
    assert!(matches!(
        store
            .inbox_update(
                "wn".into(),
                sender.clone(),
                notice.id.clone(),
                UpdateMessageRequest::Withdraw(true),
                T0 + 2,
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    assert!(matches!(
        store
            .inbox_update(
                "wa".into(),
                Coordinator::admin(),
                message.id.clone(),
                UpdateMessageRequest::Withdraw(true),
                T0 + 2,
            )
            .await,
        Err(StoreError::Forbidden)
    ));
    let (other_id, other_credential) = owner(&store).await;
    let other = Coordinator::worker(other_id, &other_credential);
    assert!(matches!(
        store
            .inbox_update(
                "wo".into(),
                other,
                message.id.clone(),
                UpdateMessageRequest::Withdraw(true),
                T0 + 2,
            )
            .await,
        Err(StoreError::Forbidden)
    ));

    let (withdrawn, event, replay) = store
        .inbox_update(
            "w1".into(),
            sender.clone(),
            message.id.clone(),
            UpdateMessageRequest::Withdraw(true),
            T0 + 3,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(withdrawn.withdrawn_at_ms, Some(T0 + 3));
    assert!(!withdrawn.is_decision_pending());
    assert_eq!(
        event.expect("withdrawal invalidation").kind,
        "inbox.changed"
    );

    // Repeating withdrawal returns the same lifecycle state without moving the stamp.
    let (same, event, _) = store
        .inbox_update(
            "w2".into(),
            sender,
            message.id.clone(),
            UpdateMessageRequest::Withdraw(true),
            T0 + 4,
        )
        .await
        .unwrap();
    assert_eq!(same.withdrawn_at_ms, Some(T0 + 3));
    assert!(event.is_none());

    // Answering a withdrawn request is rejected; withdrawing an answered request is rejected.
    assert!(matches!(
        store
            .inbox_answer_preflight(
                "late".into(),
                Coordinator::admin(),
                message.id.clone(),
                free_text("too late"),
            )
            .await,
        Err(StoreError::InboxWithdrawn)
    ));

    let unique = WorkerId::generate();
    let (sender2_id, sender2_credential) = pair_as(&store, unique.as_str()).await;
    common::worker::connect(&store, &sender2_id, &[]).await;
    let task2 = claimed_task(&store, &sender2_id).await;
    let sender2 = Coordinator::worker(sender2_id, &sender2_credential);
    let answered = store
        .inbox_create(
            "a".into(),
            sender2.clone(),
            decide("Answer me", task2.clone(), &[]),
            T0 + 5,
        )
        .await
        .unwrap()
        .0;
    answer(
        &store,
        "ans",
        Coordinator::admin(),
        &answered.id,
        task2,
        free_text("yes"),
    )
    .await
    .unwrap();
    assert!(matches!(
        store
            .inbox_update(
                "wa2".into(),
                sender2,
                answered.id,
                UpdateMessageRequest::Withdraw(true),
                T0 + 6,
            )
            .await,
        Err(StoreError::InboxAlreadyAnswered)
    ));
}

/// The answer path deliberately separates preflight from durable recording so the Hub can
/// relay an Append between them. A withdrawal can race that recording boundary, but the
/// single writer accepts exactly one terminal lifecycle field: answer or withdrawal.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_answer_record_and_withdraw_keep_one_terminal_state() {
    let store = Arc::new(HubStore::open_in_memory().unwrap());
    let (sender_id, sender_credential) = enrolled(&store).await;
    let task_id = claimed_task(&store, &sender_id).await;
    let sender = Coordinator::worker(sender_id, &sender_credential);
    let message = store
        .inbox_create(
            "answer-withdraw".into(),
            sender.clone(),
            decide("Choose one", task_id.clone(), &[("accept", "Accept")]),
            T0,
        )
        .await
        .unwrap()
        .0;
    let request = choice("accept");
    let AnswerPreparation::Ready(ready) = store
        .inbox_answer_preflight(
            "answer-race".into(),
            Coordinator::admin(),
            message.id.clone(),
            request.clone(),
        )
        .await
        .unwrap()
    else {
        panic!("a pending decision must reach answer preflight");
    };
    let reply = append_reply(task_id, &message.id, ControlOutcome::Accepted);
    let barrier = Arc::new(tokio::sync::Barrier::new(2));

    let answer_store = Arc::clone(&store);
    let answer_barrier = Arc::clone(&barrier);
    let answer_message_id = message.id.clone();
    let answer_job = tokio::spawn(async move {
        answer_barrier.wait().await;
        answer_store
            .inbox_answer_record(
                "answer-race".into(),
                store::inbox::AnswerCommit {
                    caller_scope: Coordinator::admin().idempotency_caller().to_owned(),
                    responder: ready.responder,
                },
                answer_message_id,
                request,
                reply,
                T0 + 10,
            )
            .await
    });

    let withdraw_store = Arc::clone(&store);
    let withdraw_message_id = message.id.clone();
    let withdraw_job = tokio::spawn(async move {
        barrier.wait().await;
        withdraw_store
            .inbox_update(
                "withdraw-race".into(),
                sender,
                withdraw_message_id,
                UpdateMessageRequest::Withdraw(true),
                T0 + 11,
            )
            .await
    });

    let answered = answer_job.await.unwrap();
    let withdrawn = withdraw_job.await.unwrap();
    let answer_won = answered.is_ok();
    assert_ne!(
        answer_won,
        withdrawn.is_ok(),
        "answer and withdrawal cannot both commit: answer={answered:?}, withdraw={withdrawn:?}"
    );
    if answer_won {
        let (message, event, replay) = answered.unwrap();
        assert!(!replay);
        assert!(event.is_some());
        assert!(message.answer.is_some());
        assert_eq!(message.withdrawn_at_ms, None);
        assert!(matches!(withdrawn, Err(StoreError::InboxAlreadyAnswered)));
    } else {
        let (message, event, replay) = withdrawn.unwrap();
        assert!(!replay);
        assert!(event.is_some());
        assert!(message.answer.is_none());
        assert!(message.withdrawn_at_ms.is_some());
        assert!(matches!(answered, Err(StoreError::InboxWithdrawn)));
    }

    let stored = store
        .inbox_get(Coordinator::admin(), message.id)
        .await
        .unwrap();
    assert_eq!(stored.answer.is_some(), answer_won);
    assert_eq!(stored.withdrawn_at_ms.is_some(), !answer_won);
    assert!(!stored.is_decision_pending());
}

#[tokio::test]
async fn a_repaired_pending_worker_cannot_withdraw_its_old_decision_request() {
    let store = HubStore::open_in_memory().unwrap();
    let (sender_id, sender_credential) = enrolled(&store).await;
    let task_id = claimed_task(&store, &sender_id).await;
    let sender = Coordinator::worker(sender_id.clone(), &sender_credential);
    let message = store
        .inbox_create(
            "pre-revocation".into(),
            sender,
            decide("Still needed?", task_id, &[]),
            T0,
        )
        .await
        .unwrap()
        .0;

    store
        .revoke_worker(sender_id.clone(), T0 + 1)
        .await
        .unwrap();
    let (repaired_id, repaired_credential) = pair_as(&store, sender_id.as_str()).await;
    assert_eq!(repaired_id, sender_id);
    let repaired = Coordinator::worker(sender_id.clone(), &repaired_credential);

    let denied = store
        .inbox_update(
            "repaired-withdraw".into(),
            repaired.clone(),
            message.id.clone(),
            UpdateMessageRequest::Withdraw(true),
            T0 + 2,
        )
        .await;
    assert!(matches!(denied, Err(StoreError::Forbidden)), "{denied:?}");
    assert!(store
        .inbox_get(Coordinator::admin(), message.id.clone())
        .await
        .unwrap()
        .withdrawn_at_ms
        .is_none());

    store.approve_worker(sender_id, T0 + 3).await.unwrap();
    let (withdrawn, _, replay) = store
        .inbox_update(
            "approved-withdraw".into(),
            repaired,
            message.id,
            UpdateMessageRequest::Withdraw(true),
            T0 + 4,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(withdrawn.withdrawn_at_ms, Some(T0 + 4));
}

#[tokio::test]
async fn summary_aggregates_pending_decisions_and_unread_notices_across_pages() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, credential) = owner(&store).await;
    let sender = Coordinator::worker(owner_id.clone(), &credential);
    let mut two_slots = inventory(&[]);
    two_slots.slots = 2;
    store
        .record_inventory(owner_id.clone(), two_slots, T0)
        .await
        .unwrap();
    let first_task = claimed_task(&store, &owner_id).await;
    let second_task = submit(&store, "second", definition("Second")).await;
    store
        .claim_task(owner_id.clone(), claim_slot(&second_task, "slot-2"), T0)
        .await
        .expect("claim second");

    // First task has one pending decision beyond many routine notices, plus one answered
    // decision and one unread notice. Routine notices never count as pending decisions.
    let (pending, _, _) = store
        .inbox_create(
            "pending".into(),
            sender.clone(),
            decide("Deploy?", first_task.clone(), &[("yes", "Yes")]),
            T0 + 10,
        )
        .await
        .unwrap();
    let (answered, _, _) = store
        .inbox_create(
            "answered".into(),
            sender.clone(),
            decide("Old?", first_task.clone(), &[]),
            T0 + 11,
        )
        .await
        .unwrap();
    answer(
        &store,
        "old-answer",
        Coordinator::admin(),
        &answered.id,
        first_task.clone(),
        free_text("done"),
    )
    .await
    .unwrap();
    for index in 0..6 {
        store
            .inbox_create(
                format!("notice-{index}"),
                sender.clone(),
                create("FYI", first_task.clone()),
                T0 + 20 + index,
            )
            .await
            .unwrap();
    }
    store
        .inbox_create(
            "second-decision".into(),
            sender,
            decide("Second?", second_task.clone(), &[]),
            T0 + 30,
        )
        .await
        .unwrap();

    // Read one notice, but leave another unread; the read marker never changes decision state.
    let unread = store
        .inbox_list(Coordinator::admin(), 20, None)
        .await
        .unwrap()
        .messages
        .into_iter()
        .find(|message| message.decision.is_none())
        .unwrap();
    store
        .inbox_update(
            "mark".into(),
            Coordinator::admin(),
            unread.id.clone(),
            UpdateMessageRequest::Read(true),
            T0 + 40,
        )
        .await
        .unwrap();
    let pending_after_read = store
        .inbox_get(Coordinator::admin(), pending.id.clone())
        .await
        .unwrap();
    assert!(pending_after_read.is_decision_pending());

    let page = store
        .inbox_summary(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert_eq!(page.tasks.len(), 2);
    let first_summary = page
        .tasks
        .iter()
        .find(|entry| entry.task_id == first_task)
        .unwrap();
    assert_eq!(first_summary.pending_decision_count, 1);
    assert_eq!(first_summary.unread_notice_count, 5);
    let second_summary = page
        .tasks
        .iter()
        .find(|entry| entry.task_id == second_task)
        .unwrap();
    assert_eq!(second_summary.pending_decision_count, 1);
    assert_eq!(second_summary.unread_notice_count, 0);

    // Owner shares the bounded projection and can page through it independently of Inbox pages.
    let mut cursor = None;
    let mut seen = Vec::new();
    loop {
        let page = store
            .inbox_summary(
                Coordinator::worker(owner_id.clone(), &credential),
                1,
                cursor.map(|task_id| protocol::InboxSummaryCursor { task_id }),
            )
            .await
            .unwrap();
        assert!(page.tasks.len() <= 1);
        seen.extend(page.tasks.into_iter().map(|entry| entry.task_id));
        cursor = page
            .next_cursor
            .map(|raw| protocol::InboxSummaryCursor::decode(&raw).unwrap().task_id);
        if cursor.is_none() {
            break;
        }
    }
    seen.sort();
    let mut expected = vec![first_task, second_task];
    expected.sort();
    assert_eq!(seen, expected);
}

#[tokio::test]
async fn demotion_removes_shared_inbox_visibility() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, credential) = owner(&store).await;
    let task_id = claimed_task(&store, &owner_id).await;
    let caller = Coordinator::worker(owner_id.clone(), &credential);
    let (message, _, _) = store
        .inbox_create("d".into(), caller, create("owner note", task_id), T0)
        .await
        .unwrap();

    store
        .update_worker_attributes(
            owner_id.clone(),
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Worker),
                ..Default::default()
            },
            T0 + 1,
        )
        .await
        .unwrap();
    let caller = Coordinator::worker(owner_id, &credential);
    assert!(matches!(
        store.inbox_get(caller.clone(), message.id.clone()).await,
        Err(StoreError::OwnerTierRequired)
    ));
    assert!(matches!(
        store.inbox_list(caller, 20, None).await,
        Err(StoreError::OwnerTierRequired)
    ));
    assert_eq!(
        store
            .inbox_get(Coordinator::admin(), message.id)
            .await
            .unwrap()
            .markdown,
        "owner note"
    );
}

#[tokio::test]
async fn inbox_summary_for_space_filters_before_grouping_and_paging() {
    let store = HubStore::open_in_memory().unwrap();
    common::space::create_space(&store, "ops").await;
    let (worker_id, credential) = enrolled(&store).await;
    let mut two_slots = inventory(&[]);
    two_slots.slots = 2;
    store
        .record_inventory(worker_id.clone(), two_slots, T0)
        .await
        .unwrap();
    store
        .put_space_grant(
            SpaceId::new("ops"),
            worker_id.clone(),
            PutSpaceGrantRequest {
                level: SpaceAccessLevel::Collaborate,
            },
            T0,
        )
        .await
        .unwrap();

    let general = claimed_task(&store, &worker_id).await;
    let mut ops_definition = definition("Ops task");
    ops_definition.space_id = SpaceId::new("ops");
    let ops = submit(&store, "ops-task", ops_definition).await;
    store
        .claim_task(worker_id.clone(), claim_slot(&ops, "slot-2"), T0)
        .await
        .unwrap();

    let caller = Coordinator::worker(worker_id, &credential);
    for (key, task_id, markdown) in [
        ("general-message", general.clone(), "General notice"),
        ("ops-message", ops.clone(), "Ops notice"),
    ] {
        store
            .inbox_create(key.into(), caller.clone(), create(markdown, task_id), T0)
            .await
            .unwrap();
    }

    let all = store
        .inbox_summary(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert_eq!(all.tasks.len(), 2);

    let ops_page = store
        .inbox_summary_for_space(Coordinator::admin(), 20, None, SpaceId::new("ops"))
        .await
        .unwrap();
    assert_eq!(ops_page.tasks.len(), 1);
    assert_eq!(ops_page.tasks[0].task_id, ops);
    assert_eq!(ops_page.tasks[0].unread_notice_count, 1);

    let general_page = store
        .inbox_summary_for_space(Coordinator::admin(), 20, None, SpaceId::new("general"))
        .await
        .unwrap();
    assert_eq!(general_page.tasks.len(), 1);
    assert_eq!(general_page.tasks[0].task_id, general);
}

#[tokio::test]
async fn messages_and_answers_survive_a_reopen() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("hub/hub.sqlite");
    let (message_id, task_id) = {
        let store = HubStore::open(&path).unwrap();
        let (owner_id, credential) = owner(&store).await;
        let task_id = claimed_task(&store, &owner_id).await;
        let caller = Coordinator::worker(owner_id, &credential);
        let mut ids = Vec::new();
        for (index, markdown) in ["one", "two", "three"].iter().enumerate() {
            let (message, _, _) = store
                .inbox_create(
                    format!("page-{index}"),
                    caller.clone(),
                    create(markdown, task_id.clone()),
                    T0 + index as i64,
                )
                .await
                .unwrap();
            ids.push(message.id);
        }
        let (decision, _, _) = store
            .inbox_create(
                "decision".into(),
                caller.clone(),
                decide("Pick", task_id.clone(), &[("a", "A")]),
                T0 + 10,
            )
            .await
            .unwrap();
        answer(
            &store,
            "persist",
            Coordinator::admin(),
            &decision.id,
            task_id.clone(),
            choice("a"),
        )
        .await
        .unwrap();
        let first = store
            .inbox_list(Coordinator::admin(), 2, None)
            .await
            .unwrap();
        assert_eq!(first.messages.len(), 2);
        let cursor = protocol::InboxCursor::decode(&first.next_cursor.expect("cursor")).unwrap();
        let second = store
            .inbox_list(Coordinator::admin(), 2, Some(cursor))
            .await
            .unwrap();
        assert_eq!(second.messages.len(), 2);
        assert!(second.next_cursor.is_none());
        (decision.id, task_id)
    };

    let reopened = HubStore::open(&path).unwrap();
    let message = reopened
        .inbox_get(Coordinator::admin(), message_id)
        .await
        .unwrap();
    assert_eq!(message.task_id, task_id);
    assert_eq!(message.markdown, "Pick");
    let record = message.answer.expect("persisted answer");
    assert_eq!(record.choice_id.as_deref(), Some("a"));
    assert_eq!(record.answered_by, InboxResponder::Admin);
    assert_eq!(record.append_result.outcome, ControlOutcome::Accepted);
    let summary = reopened
        .inbox_summary(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert_eq!(summary.tasks.len(), 1);
    assert_eq!(summary.tasks[0].pending_decision_count, 0);
    assert_eq!(summary.tasks[0].unread_notice_count, 3);
}

#[tokio::test]
async fn escaped_content_shortens_a_page_without_losing_equal_time_messages() {
    let store = HubStore::open_in_memory().unwrap();
    let (sender, token) = owner(&store).await;
    let task_id = claimed_task(&store, &sender).await;
    let caller = Coordinator::worker(sender, &token);
    let content = "\u{0001}".repeat(protocol::MAX_INBOX_MARKDOWN_BYTES);
    for index in 0..7 {
        store
            .inbox_create(
                format!("note-{index}"),
                caller.clone(),
                create(&content, task_id.clone()),
                T0,
            )
            .await
            .unwrap();
    }
    let first = store
        .inbox_list(Coordinator::admin(), 20, None)
        .await
        .unwrap();
    assert!(serde_json::to_vec(&first.messages).unwrap().len() <= 2 * 1024 * 1024);
    let cursor = protocol::InboxCursor::decode(&first.next_cursor.unwrap()).unwrap();
    let second = store
        .inbox_list(Coordinator::admin(), 20, Some(cursor))
        .await
        .unwrap();
    assert!(second.next_cursor.is_none());
    let ids: Vec<_> = first
        .messages
        .iter()
        .chain(&second.messages)
        .map(|message| &message.id)
        .collect();
    assert_eq!(ids.len(), 7);
    assert!(ids.windows(2).all(|pair| pair[0] > pair[1]));
}

#[tokio::test]
async fn admin_sets_and_clears_the_shared_read_marker_for_every_reader() {
    let store = HubStore::open_in_memory().unwrap();
    let (sender_id, sender_credential) = enrolled(&store).await;
    let task_id = claimed_task(&store, &sender_id).await;
    let sender = Coordinator::worker(sender_id, &sender_credential);
    let (owner_id, owner_credential) = owner(&store).await;
    let owner_reader = Coordinator::worker(owner_id, &owner_credential);

    let (notice, _, _) = store
        .inbox_create(
            "shared-read-notice".into(),
            sender.clone(),
            create("FYI", task_id.clone()),
            T0,
        )
        .await
        .unwrap();
    let (decision, _, _) = store
        .inbox_create(
            "shared-read-decision".into(),
            sender,
            decide("Proceed?", task_id, &[("yes", "Yes")]),
            T0 + 1,
        )
        .await
        .unwrap();

    // Reads never mark a message, for Admin or any other global reader.
    assert_eq!(
        store
            .inbox_get(Coordinator::admin(), notice.id.clone())
            .await
            .unwrap()
            .read_at_ms,
        None
    );
    assert_eq!(
        store
            .inbox_get(owner_reader.clone(), notice.id.clone())
            .await
            .unwrap()
            .read_at_ms,
        None
    );
    let summary = store
        .inbox_summary(owner_reader.clone(), 20, None)
        .await
        .unwrap();
    assert_eq!(summary.tasks[0].pending_decision_count, 1);
    assert_eq!(summary.tasks[0].unread_notice_count, 1);

    // Even an Owner-tier Worker cannot set or clear the Admin-only shared marker.
    for (key, read) in [("owner-read", true), ("owner-clear", false)] {
        assert!(matches!(
            store
                .inbox_update(
                    key.into(),
                    owner_reader.clone(),
                    notice.id.clone(),
                    UpdateMessageRequest::Read(read),
                    T0 + 2,
                )
                .await,
            Err(StoreError::Forbidden)
        ));
    }
    assert_eq!(
        store
            .inbox_get(Coordinator::admin(), notice.id.clone())
            .await
            .unwrap()
            .read_at_ms,
        None
    );

    // Admin set: one stamp is shared by every reader, and the pending decision is unaffected.
    let (marked, event, replay) = store
        .inbox_update(
            "mark".into(),
            Coordinator::admin(),
            notice.id.clone(),
            UpdateMessageRequest::Read(true),
            T0 + 3,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(marked.read_at_ms, Some(T0 + 3));
    assert_eq!(
        event.expect("shared marker invalidation").kind,
        "inbox.changed"
    );
    for reader in [Coordinator::admin(), owner_reader.clone()] {
        assert_eq!(
            store
                .inbox_get(reader, notice.id.clone())
                .await
                .unwrap()
                .read_at_ms,
            Some(T0 + 3)
        );
    }
    let pending = store
        .inbox_get(owner_reader.clone(), decision.id.clone())
        .await
        .unwrap();
    assert_eq!(pending.read_at_ms, None);
    assert!(pending.is_decision_pending());
    let summary = store
        .inbox_summary(owner_reader.clone(), 20, None)
        .await
        .unwrap();
    assert_eq!(summary.tasks[0].pending_decision_count, 1);
    assert_eq!(summary.tasks[0].unread_notice_count, 0);

    // Admin clear: `read: false` removes the stamp for everyone and re-surfaces the notice.
    let (cleared, event, replay) = store
        .inbox_update(
            "clear".into(),
            Coordinator::admin(),
            notice.id.clone(),
            UpdateMessageRequest::Read(false),
            T0 + 4,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(cleared.read_at_ms, None);
    assert_eq!(
        event.expect("shared marker invalidation").kind,
        "inbox.changed"
    );
    for reader in [Coordinator::admin(), owner_reader.clone()] {
        assert_eq!(
            store
                .inbox_get(reader, notice.id.clone())
                .await
                .unwrap()
                .read_at_ms,
            None
        );
    }
    let summary = store
        .inbox_summary(owner_reader.clone(), 20, None)
        .await
        .unwrap();
    assert_eq!(summary.tasks[0].pending_decision_count, 1);
    assert_eq!(summary.tasks[0].unread_notice_count, 1);

    // Repeating the already-stored value changes nothing and publishes nothing.
    let (same, event, replay) = store
        .inbox_update(
            "clear-again".into(),
            Coordinator::admin(),
            notice.id,
            UpdateMessageRequest::Read(false),
            T0 + 5,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(same.read_at_ms, None);
    assert!(event.is_none());
}

#[tokio::test]
async fn withdrawal_between_answer_preflight_and_record_keeps_the_withdrawal() {
    let store = HubStore::open_in_memory().unwrap();
    let (sender_id, sender_credential) = enrolled(&store).await;
    let task_id = claimed_task(&store, &sender_id).await;
    let sender = Coordinator::worker(sender_id, &sender_credential);
    let message = store
        .inbox_create(
            "race".into(),
            sender.clone(),
            decide("Ship it?", task_id.clone(), &[("ship", "Ship")]),
            T0,
        )
        .await
        .unwrap()
        .0;

    // The Hub preflights, relays the Append, then records. A withdrawal that commits
    // between preflight and record wins; the stale answer record is rejected.
    let AnswerPreparation::Ready(ready) = store
        .inbox_answer_preflight(
            "answer-race".into(),
            Coordinator::admin(),
            message.id.clone(),
            choice("ship"),
        )
        .await
        .unwrap()
    else {
        panic!("a pending decision must pass answer preflight");
    };
    let (withdrawn, event, replay) = store
        .inbox_update(
            "withdraw-race".into(),
            sender,
            message.id.clone(),
            UpdateMessageRequest::Withdraw(true),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(withdrawn.withdrawn_at_ms, Some(T0 + 1));
    assert_eq!(
        event.expect("withdrawal invalidation").kind,
        "inbox.changed"
    );

    let refused = store
        .inbox_answer_record(
            "answer-race".into(),
            store::inbox::AnswerCommit {
                caller_scope: Coordinator::admin().idempotency_caller().to_owned(),
                responder: ready.responder,
            },
            message.id.clone(),
            choice("ship"),
            append_reply(task_id, &message.id, ControlOutcome::Accepted),
            T0 + 2,
        )
        .await;
    assert!(
        matches!(refused, Err(StoreError::InboxWithdrawn)),
        "{refused:?}"
    );

    // No answer was recorded, and the same key still sees the withdrawal instead of a replay.
    let stored = store
        .inbox_get(Coordinator::admin(), message.id.clone())
        .await
        .unwrap();
    assert!(stored.answer.is_none());
    assert_eq!(stored.withdrawn_at_ms, Some(T0 + 1));
    assert!(matches!(
        store
            .inbox_answer_preflight(
                "answer-race".into(),
                Coordinator::admin(),
                message.id,
                choice("ship"),
            )
            .await,
        Err(StoreError::InboxWithdrawn)
    ));
}

#[tokio::test]
async fn mixed_inbox_pages_keep_every_lifecycle_state_across_cursors() {
    let store = HubStore::open_in_memory().unwrap();
    let (sender_id, sender_credential) = enrolled(&store).await;
    let task_id = claimed_task(&store, &sender_id).await;
    let sender = Coordinator::worker(sender_id, &sender_credential);

    let mut created = Vec::new();
    let (unread_notice, _, _) = store
        .inbox_create(
            "unread-notice".into(),
            sender.clone(),
            create("unread", task_id.clone()),
            T0,
        )
        .await
        .unwrap();
    created.push(unread_notice.clone());
    let (pending, _, _) = store
        .inbox_create(
            "pending".into(),
            sender.clone(),
            decide("Pending?", task_id.clone(), &[("yes", "Yes")]),
            T0,
        )
        .await
        .unwrap();
    created.push(pending.clone());
    let (read_notice, _, _) = store
        .inbox_create(
            "read-notice".into(),
            sender.clone(),
            create("read later", task_id.clone()),
            T0,
        )
        .await
        .unwrap();
    created.push(read_notice.clone());
    let (answered, _, _) = store
        .inbox_create(
            "answered".into(),
            sender.clone(),
            decide("Answer me", task_id.clone(), &[("yes", "Yes")]),
            T0,
        )
        .await
        .unwrap();
    created.push(answered.clone());
    let (withdrawn, _, _) = store
        .inbox_create(
            "withdrawn".into(),
            sender.clone(),
            decide("Withdraw me", task_id.clone(), &[]),
            T0,
        )
        .await
        .unwrap();
    created.push(withdrawn.clone());
    let (tail_notice, _, _) = store
        .inbox_create(
            "tail-notice".into(),
            sender.clone(),
            create("tail", task_id.clone()),
            T0,
        )
        .await
        .unwrap();
    created.push(tail_notice);

    answer(
        &store,
        "answer-d",
        Coordinator::admin(),
        &answered.id,
        task_id.clone(),
        choice("yes"),
    )
    .await
    .unwrap();
    store
        .inbox_update(
            "withdraw-e".into(),
            sender,
            withdrawn.id.clone(),
            UpdateMessageRequest::Withdraw(true),
            T0 + 1,
        )
        .await
        .unwrap();
    store
        .inbox_update(
            "mark-read".into(),
            Coordinator::admin(),
            read_notice.id.clone(),
            UpdateMessageRequest::Read(true),
            T0 + 2,
        )
        .await
        .unwrap();

    let mut expected: Vec<(i64, String)> = created
        .iter()
        .map(|message| (message.created_at_ms, message.id.clone()))
        .collect();
    expected.sort_by(|left, right| right.cmp(left));

    let mut seen = Vec::new();
    let mut cursor = None;
    loop {
        let page = store
            .inbox_list(Coordinator::admin(), 2, cursor)
            .await
            .unwrap();
        let full = page.messages.len() == 2;
        seen.extend(page.messages);
        match page.next_cursor {
            Some(raw) => {
                assert!(full, "a non-final page must be full");
                cursor = Some(protocol::InboxCursor::decode(&raw).unwrap());
            }
            None => break,
        }
    }
    assert_eq!(seen.len(), created.len());
    let order: Vec<(i64, String)> = seen
        .iter()
        .map(|message| (message.created_at_ms, message.id.clone()))
        .collect();
    assert_eq!(order, expected);

    let find = |id: &str| {
        seen.iter()
            .find(|message| message.id == id)
            .expect("message present")
    };
    assert!(find(&pending.id).is_decision_pending());
    let answered = find(&answered.id);
    assert_eq!(
        answered.answer.as_ref().unwrap().choice_id.as_deref(),
        Some("yes")
    );
    assert!(!answered.is_decision_pending());
    let withdrawn = find(&withdrawn.id);
    assert_eq!(withdrawn.withdrawn_at_ms, Some(T0 + 1));
    assert!(withdrawn.answer.is_none());
    assert!(!withdrawn.is_decision_pending());
    assert_eq!(find(&read_notice.id).read_at_ms, Some(T0 + 2));
    assert_eq!(find(&unread_notice.id).read_at_ms, None);
}
