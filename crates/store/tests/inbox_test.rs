//! Shared Inbox semantics: originating-Task sender authority, sender attribution, the
//! Admin-only read marker, idempotent replay, invalidations, and persistence.

use protocol::{CreateMessageRequest, PermissionTier, UpdateMessageRequest, WorkerId};
use store::access::Coordinator;
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, claim_slot, definition, submit};
use common::worker::{enrolled, inventory, other, pair_as};
use common::T0;

const KEY: &str = "inbox-key";

fn create(markdown: &str, task_id: protocol::TaskId) -> CreateMessageRequest {
    CreateMessageRequest {
        markdown: markdown.to_owned(),
        task_id,
    }
}

async fn owner(store: &HubStore) -> (WorkerId, String) {
    let (worker_id, credential) = enrolled(store).await;
    store
        .update_worker_attributes(
            worker_id.clone(),
            protocol::WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0,
        )
        .await
        .unwrap();
    (worker_id, credential)
}

async fn claimed_task(store: &HubStore, worker_id: &WorkerId) -> protocol::TaskId {
    let task_id = submit(store, "task", definition("Verify")).await;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0)
        .await
        .expect("claim");
    task_id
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
        .inbox_get(caller.clone(), first.id.clone())
        .await
        .unwrap();
    let second_read = store
        .inbox_get(caller.clone(), second.id.clone())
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

    let page = store.inbox_list(caller, 20, None).await.unwrap();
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
async fn only_the_sender_reads_its_messages_and_owners_must_claim_the_task() {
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
                create("missing", protocol::TaskId::new("ABCDEFGHJKMNPQRS")),
                T0
            )
            .await,
        Err(StoreError::NotFound)
    ));

    store
        .claim_task(owner_id.clone(), claim(&readable), T0)
        .await
        .expect("owner claims task");
    let (message, _, _) = store
        .inbox_create("o".into(), owner_caller, create("owner note", readable), T0)
        .await
        .unwrap();

    let (stranger_id, stranger_credential) = pair_as(&store, other().as_str()).await;
    let stranger = Coordinator::worker(stranger_id, &stranger_credential);
    assert!(matches!(
        store.inbox_get(stranger, message.id.clone()).await,
        Err(StoreError::NotFound)
    ));

    // Admin reads every message regardless of sender or Task reference.
    let page = store
        .inbox_list(Coordinator::Admin, 20, None)
        .await
        .unwrap();
    assert_eq!(page.messages.len(), 1);
    assert_eq!(page.messages[0].id, message.id);
    assert_eq!(page.messages[0].sender_worker_id, owner_id);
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
                Coordinator::Admin,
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

    let (marked, event, replay) = store
        .inbox_update(
            "mark".into(),
            Coordinator::Admin,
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
            Coordinator::Admin,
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
async fn demotion_keeps_a_claimed_sender_message_readable() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, credential) = owner(&store).await;
    let task_id = claimed_task(&store, &owner_id).await;
    let caller = Coordinator::worker(owner_id.clone(), &credential);
    let (message, _, _) = store
        .inbox_create(
            "d".into(),
            caller,
            create("owner note", task_id.clone()),
            T0,
        )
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
    let caller = Coordinator::worker(owner_id.clone(), &credential);
    let read = store
        .inbox_get(caller.clone(), message.id.clone())
        .await
        .unwrap();
    assert_eq!(read.sender_worker_id, owner_id);
    assert_eq!(read.task_id, task_id);
    assert_eq!(
        store
            .inbox_list(caller, 20, None)
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
    assert_eq!(
        store
            .inbox_list(Coordinator::Admin, 20, None)
            .await
            .unwrap()
            .messages
            .len(),
        1
    );
}

#[tokio::test]
async fn messages_are_paged_newest_first_and_survive_a_reopen() {
    let home = tempfile::tempdir().unwrap();
    let path = home.path().join("hub/hub.sqlite");
    let message_id = {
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
        let first = store.inbox_list(caller.clone(), 2, None).await.unwrap();
        assert_eq!(first.messages.len(), 2);
        assert_eq!(first.messages[0].markdown, "three");
        let cursor = protocol::InboxCursor::decode(&first.next_cursor.expect("cursor")).unwrap();
        let second = store.inbox_list(caller, 2, Some(cursor)).await.unwrap();
        assert_eq!(second.messages.len(), 1);
        assert_eq!(second.messages[0].markdown, "one");
        assert!(second.next_cursor.is_none());
        ids[2].clone()
    };

    let reopened = HubStore::open(&path).unwrap();
    let message = reopened
        .inbox_get(Coordinator::Admin, message_id)
        .await
        .unwrap();
    assert_eq!(message.markdown, "three");
    assert_eq!(message.read_at_ms, None);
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
    let first = store.inbox_list(caller.clone(), 20, None).await.unwrap();
    assert!(serde_json::to_vec(&first.messages).unwrap().len() <= 2 * 1024 * 1024);
    let cursor = protocol::InboxCursor::decode(&first.next_cursor.unwrap()).unwrap();
    let second = store.inbox_list(caller, 20, Some(cursor)).await.unwrap();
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
async fn inbox_messages_are_immutable_after_creation() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let task_id = claimed_task(&store, &worker_id).await;
    let caller = Coordinator::worker(worker_id, &credential);
    let (message, _, _) = store
        .inbox_create("c".into(), caller.clone(), create("original", task_id), T0)
        .await
        .unwrap();
    assert_eq!(message.markdown, "original");
    // The read marker is the only mutable field and never changes content or created time.
    let (marked, _, _) = store
        .inbox_update(
            "m".into(),
            Coordinator::Admin,
            message.id.clone(),
            UpdateMessageRequest::Read(true),
            T0 + 5,
        )
        .await
        .unwrap();
    assert_eq!(marked.markdown, "original");
    assert_eq!(marked.created_at_ms, T0);
    assert_eq!(marked.read_at_ms, Some(T0 + 5));
    // There is no content-update path: a sender read attempt is refused.
    assert!(matches!(
        store
            .inbox_update(
                "w".into(),
                caller,
                message.id,
                UpdateMessageRequest::Read(false),
                T0 + 6
            )
            .await,
        Err(StoreError::Forbidden)
    ));
}
