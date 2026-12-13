//! Shared Inbox semantics: sender authority, Task scope, the Admin-only read marker,
//! idempotent replay, invalidations, and persistence.

use protocol::{CreateMessageRequest, PermissionTier, UpdateMessageRequest, WorkerId};
use store::access::Coordinator;
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, definition, submit};
use common::worker::{enrolled, other, pair_as};
use common::T0;

const KEY: &str = "inbox-key";

fn create(markdown: &str, task_id: Option<protocol::TaskId>) -> CreateMessageRequest {
    CreateMessageRequest {
        markdown: markdown.to_owned(),
        task_id,
    }
}

fn replace(markdown: &str) -> UpdateMessageRequest {
    UpdateMessageRequest::Markdown(markdown.to_owned())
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

    assert!(matches!(
        store
            .inbox_create(KEY.into(), caller.clone(), create("no task", None), T0)
            .await,
        Err(StoreError::InvalidInput(_))
    ));

    let unclaimed = submit(&store, "unclaimed", definition("Unclaimed")).await;
    assert!(matches!(
        store
            .inbox_create(
                "k2".into(),
                caller.clone(),
                create("unclaimed", Some(unclaimed)),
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
            create("claimed", Some(task_id.clone())),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(message.sender_worker_id, worker_id);
    assert_eq!(message.task_id, Some(task_id));
    assert_eq!(message.read_at_ms, None);
    assert_eq!(event.expect("invalidation").kind, "inbox.changed");

    let (again, event, replay) = store
        .inbox_create(
            KEY.into(),
            caller.clone(),
            create("claimed", Some(message.task_id.clone().unwrap())),
            T0,
        )
        .await
        .unwrap();
    assert!(replay);
    assert!(event.is_none());
    assert_eq!(again.id, message.id);

    // The same key with different content is a conflict, not a silent overwrite.
    assert!(matches!(
        store
            .inbox_create(
                KEY.into(),
                caller,
                create("different", Some(message.task_id.clone().unwrap())),
                T0
            )
            .await,
        Err(StoreError::IdempotencyConflict)
    ));
}

#[tokio::test]
async fn only_the_sender_reads_its_messages_and_owners_need_no_task() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, owner_credential) = owner(&store).await;
    let owner_caller = Coordinator::worker(owner_id.clone(), &owner_credential);
    let (message, _, _) = store
        .inbox_create("o".into(), owner_caller, create("owner note", None), T0)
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
    assert!(page.next_cursor.is_none());

    // An Owner may reference any existing Task but never a missing one.
    let task_id = submit(&store, "owner-task", definition("Any")).await;
    let owner_caller = Coordinator::worker(owner_id.clone(), &owner_credential);
    store
        .inbox_create(
            "o2".into(),
            owner_caller.clone(),
            create("any task", Some(task_id)),
            T0,
        )
        .await
        .unwrap();
    assert!(matches!(
        store
            .inbox_create(
                "o3".into(),
                owner_caller,
                create("missing", Some(protocol::TaskId::new("ABCDEFGHJKMNPQRS"))),
                T0
            )
            .await,
        Err(StoreError::NotFound)
    ));
}

#[tokio::test]
async fn admin_alone_manages_the_shared_marker_and_never_writes_content() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, credential) = owner(&store).await;
    let caller = Coordinator::worker(owner_id.clone(), &credential);
    let (message, _, _) = store
        .inbox_create("m".into(), caller.clone(), create("note", None), T0)
        .await
        .unwrap();

    assert!(matches!(
        store
            .inbox_create(
                "admin".into(),
                Coordinator::Admin,
                create("admin cannot send", None),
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

    // A sender edit clears the shared marker in the same write.
    let (edited, _, _) = store
        .inbox_update(
            "edit".into(),
            caller,
            message.id.clone(),
            replace("note v2"),
            T0 + 3,
        )
        .await
        .unwrap();
    assert_eq!(edited.markdown, "note v2");
    assert_eq!(edited.read_at_ms, None);
    assert_eq!(edited.updated_at_ms, T0 + 3);

    assert!(matches!(
        store
            .inbox_update(
                "admin-edit".into(),
                Coordinator::Admin,
                message.id,
                replace("admin cannot edit"),
                T0 + 4
            )
            .await,
        Err(StoreError::Forbidden)
    ));
}

#[tokio::test]
async fn append_is_verbatim_and_replay_keeps_the_original_response() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let task_id = claimed_task(&store, &worker_id).await;
    let caller = Coordinator::worker(worker_id, &credential);
    let (message, _, _) = store
        .inbox_create(
            "c".into(),
            caller.clone(),
            create("# Head\n", Some(task_id)),
            T0,
        )
        .await
        .unwrap();

    let append = UpdateMessageRequest::Append("body".into());
    let (appended, _, replay) = store
        .inbox_update(
            "a".into(),
            caller.clone(),
            message.id.clone(),
            append.clone(),
            T0 + 1,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_eq!(appended.markdown, "# Head\nbody");

    // The replay returns the first response and never appends again.
    let (replayed, event, replay) = store
        .inbox_update(
            "a".into(),
            caller.clone(),
            message.id.clone(),
            append,
            T0 + 2,
        )
        .await
        .unwrap();
    assert!(replay);
    assert!(event.is_none());
    assert_eq!(replayed, appended);

    let oversized = UpdateMessageRequest::Append("x".repeat(protocol::MAX_INBOX_MARKDOWN_BYTES));
    assert!(matches!(
        store
            .inbox_update("big".into(), caller, message.id, oversized, T0 + 3)
            .await,
        Err(StoreError::InvalidInput(_))
    ));
}

#[tokio::test]
async fn demotion_hides_a_message_that_no_longer_has_task_scope() {
    let store = HubStore::open_in_memory().unwrap();
    let (owner_id, credential) = owner(&store).await;
    let caller = Coordinator::worker(owner_id.clone(), &credential);
    let (message, _, _) = store
        .inbox_create("d".into(), caller, create("owner note", None), T0)
        .await
        .unwrap();
    assert!(store
        .inbox_get(
            Coordinator::worker(owner_id.clone(), &credential),
            message.id.clone()
        )
        .await
        .is_ok());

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
    assert!(matches!(
        store
            .inbox_create(
                "d".into(),
                caller.clone(),
                create("owner note", None),
                T0 + 2
            )
            .await,
        Err(StoreError::InvalidInput(_))
    ));
    assert!(matches!(
        store
            .inbox_update(
                "edit".into(),
                caller.clone(),
                message.id.clone(),
                replace("unauthorized"),
                T0 + 2
            )
            .await,
        Err(StoreError::NotFound)
    ));
    assert!(matches!(
        store.inbox_get(caller.clone(), message.id).await,
        Err(StoreError::NotFound)
    ));
    assert!(store
        .inbox_list(caller, 20, None)
        .await
        .unwrap()
        .messages
        .is_empty());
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
        let caller = Coordinator::worker(owner_id, &credential);
        let mut ids = Vec::new();
        for (index, markdown) in ["one", "two", "three"].iter().enumerate() {
            let (message, _, _) = store
                .inbox_create(
                    format!("page-{index}"),
                    caller.clone(),
                    create(markdown, None),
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
    let caller = Coordinator::worker(sender, &token);
    let content = "\u{0001}".repeat(protocol::MAX_INBOX_MARKDOWN_BYTES);
    for index in 0..7 {
        store
            .inbox_create(
                format!("note-{index}"),
                caller.clone(),
                create(&content, None),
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
