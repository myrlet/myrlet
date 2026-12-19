//! FTS5 full-text search: incremental index synchronization, snippets, validation, and
//! Space/Document authorization isolation.

use protocol::{
    CreateMessageRequest, CreateSpaceMessageRequest, CreateSpaceRequest, PendingTaskUpdate,
    PermissionTier, PutDocumentRequest, PutSpaceGrantRequest, ResultReportRequest, SearchKind,
    SpaceAccessLevel, SpaceId, WorkerUpdateRequest,
};
use store::access::Coordinator;
use store::chat::SpaceMessagePreparation;
use store::search::SearchRequest;
use store::{HubStore, StoreError};

#[path = "common/mod.rs"]
mod common;

use common::task::{claim, definition, submit};
use common::worker::{connect, enrolled, pair_as, OTHER};
use common::T0;

fn search_request(query: &str, kind: Option<SearchKind>) -> SearchRequest {
    SearchRequest {
        query: query.to_owned(),
        space_id: None,
        kind,
        limit: 20,
    }
}

fn result(observed_at_ms: i64, text: Option<&str>) -> ResultReportRequest {
    serde_json::from_value(serde_json::json!({ "observedAtMs": observed_at_ms, "text": text }))
        .unwrap()
}

async fn create_space(store: &HubStore, id: &str) {
    store
        .create_space(
            CreateSpaceRequest {
                id: SpaceId::new(id),
                name: format!("Space {id}"),
            },
            T0,
        )
        .await
        .unwrap();
}

async fn post_message(
    store: &HubStore,
    caller: Coordinator,
    space_id: &SpaceId,
    markdown: &str,
    now_ms: i64,
) -> protocol::SpaceMessage {
    let request = CreateSpaceMessageRequest {
        markdown: markdown.to_owned(),
        from_task_id: None,
        decision: None,
    };
    let key = format!("search-message-{now_ms}");
    let plan = match store
        .space_message_preflight(key.clone(), caller.clone(), space_id.clone(), request)
        .await
        .unwrap()
    {
        SpaceMessagePreparation::Ready(plan) => plan,
        SpaceMessagePreparation::Replay(_) => panic!("unexpected replay"),
    };
    store
        .space_message_record(
            key,
            caller,
            protocol::generate_message_id(),
            plan,
            Vec::new(),
            now_ms,
        )
        .await
        .unwrap()
        .0
}

async fn put_doc(store: &HubStore, id: &str, markdown: &str, expected_revision: u64, now_ms: i64) {
    store
        .put_document(
            id.to_owned(),
            PutDocumentRequest {
                markdown: markdown.to_owned(),
                expected_revision,
            },
            Coordinator::Admin,
            now_ms,
        )
        .await
        .unwrap();
}

#[tokio::test]
async fn search_indexes_tasks_messages_and_documents_incrementally() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, _credential) = enrolled(&store).await;
    let admin = Coordinator::Admin;

    // A Task's title and Result Markdown both enter the index.
    let task_id = submit(&store, "search-task-1", definition("Alpha launch plan")).await;
    store
        .claim_task(worker_id.clone(), claim(&task_id), T0)
        .await
        .unwrap();
    let found = store
        .search(
            admin.clone(),
            search_request("alpha", Some(SearchKind::Task)),
        )
        .await
        .unwrap();
    assert_eq!(found.results.len(), 1);
    let hit = &found.results[0];
    assert_eq!(hit.kind, SearchKind::Task);
    assert_eq!(hit.id, task_id.as_str());
    assert_eq!(hit.space_id, Some(SpaceId::new("general")));
    assert!(
        hit.snippet.contains("<mark>Alpha</mark>"),
        "{}",
        hit.snippet
    );
    assert_eq!(hit.timestamp_ms, T0);

    store
        .record_result(
            worker_id.clone(),
            task_id.clone(),
            result(1, Some("# Report\n\nBeta findings")),
            T0 + 1,
        )
        .await
        .unwrap();
    let found = store
        .search(
            admin.clone(),
            search_request("beta", Some(SearchKind::Task)),
        )
        .await
        .unwrap();
    assert_eq!(found.results.len(), 1);
    assert!(found.results[0].snippet.contains("<mark>Beta</mark>"));
    assert_eq!(found.results[0].timestamp_ms, T0 + 1);

    // Clearing the Result removes its terms from the index.
    store
        .record_result(worker_id.clone(), task_id.clone(), result(2, None), T0 + 2)
        .await
        .unwrap();
    let cleared = store
        .search(
            admin.clone(),
            search_request("beta", Some(SearchKind::Task)),
        )
        .await
        .unwrap();
    assert!(cleared.results.is_empty());

    // Editing an unclaimed Task's title reindexes the title.
    let draft = submit(&store, "search-task-2", definition("Gamma draft")).await;
    let update: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "title": "Delta draft" })).unwrap();
    store
        .update_task(
            "search-update".into(),
            draft.clone(),
            update,
            admin.clone(),
            T0 + 3,
        )
        .await
        .unwrap();
    assert!(store
        .search(
            admin.clone(),
            search_request("gamma", Some(SearchKind::Task))
        )
        .await
        .unwrap()
        .results
        .is_empty());
    let renamed = store
        .search(
            admin.clone(),
            search_request("delta", Some(SearchKind::Task)),
        )
        .await
        .unwrap();
    assert_eq!(renamed.results.len(), 1);
    assert_eq!(renamed.results[0].id, draft.as_str());

    // Space Chat messages are indexed; an Inbox-only message is never searchable.
    create_space(&store, "ops").await;
    let ops = SpaceId::new("ops");
    let message = post_message(&store, admin.clone(), &ops, "Omega deployment note", T0 + 4).await;
    let messages = store
        .search(
            admin.clone(),
            search_request("omega", Some(SearchKind::Message)),
        )
        .await
        .unwrap();
    assert_eq!(messages.results.len(), 1);
    assert_eq!(messages.results[0].id, message.id);
    assert_eq!(messages.results[0].space_id, Some(ops.clone()));
    assert!(messages.results[0].snippet.contains("<mark>Omega</mark>"));
    assert_eq!(messages.results[0].timestamp_ms, T0 + 4);

    let inbox_only: CreateMessageRequest = serde_json::from_value(
        serde_json::json!({ "taskId": task_id, "markdown": "Omega inbox secret" }),
    )
    .unwrap();
    store
        .inbox_create(
            "search-inbox".into(),
            Coordinator::worker(worker_id.clone(), &_credential),
            inbox_only,
            T0 + 5,
        )
        .await
        .unwrap();
    let hidden = store
        .search(
            admin.clone(),
            search_request("omega", Some(SearchKind::Message)),
        )
        .await
        .unwrap();
    assert_eq!(
        hidden.results.len(),
        1,
        "inbox_only rows stay out of the index"
    );

    // Documents index insert and update, and a Space filter excludes hub:memory.
    put_doc(&store, "hub:memory", "Shared Sigma context", 0, T0 + 6).await;
    let docs = store
        .search(
            admin.clone(),
            search_request("sigma", Some(SearchKind::Doc)),
        )
        .await
        .unwrap();
    assert_eq!(docs.results.len(), 1);
    assert_eq!(docs.results[0].id, "hub:memory");
    assert_eq!(docs.results[0].space_id, None);
    assert!(docs.results[0].snippet.contains("<mark>Sigma</mark>"));
    assert_eq!(docs.results[0].timestamp_ms, T0 + 6);

    put_doc(&store, "hub:memory", "Shared Theta context", 1, T0 + 7).await;
    assert!(store
        .search(
            admin.clone(),
            search_request("sigma", Some(SearchKind::Doc))
        )
        .await
        .unwrap()
        .results
        .is_empty());
    let updated = store
        .search(
            admin.clone(),
            search_request("theta", Some(SearchKind::Doc)),
        )
        .await
        .unwrap();
    assert_eq!(updated.results.len(), 1);
    assert_eq!(updated.results[0].timestamp_ms, T0 + 7);

    let mut scoped = search_request("theta", None);
    scoped.space_id = Some(ops.clone());
    assert!(
        store
            .search(admin.clone(), scoped)
            .await
            .unwrap()
            .results
            .is_empty(),
        "hub:memory is not part of a Space-filtered search"
    );

    // Validation rejects blank, oversized, and out-of-range requests.
    for request in [
        search_request("   ", None),
        search_request(&"x".repeat(protocol::MAX_SEARCH_QUERY_BYTES + 1), None),
        SearchRequest {
            limit: 0,
            ..search_request("alpha", None)
        },
        SearchRequest {
            limit: protocol::MAX_SEARCH_LIMIT + 1,
            ..search_request("alpha", None)
        },
    ] {
        assert!(matches!(
            store.search(admin.clone(), request).await,
            Err(StoreError::InvalidInput(_))
        ));
    }
}

#[tokio::test]
async fn search_respects_space_read_visibility_and_document_tier() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let (other_id, other_credential) = pair_as(&store, OTHER).await;
    connect(&store, &other_id, &[]).await;
    let admin = Coordinator::Admin;
    let worker = Coordinator::worker(worker_id.clone(), &credential);
    let other = Coordinator::worker(other_id.clone(), &other_credential);

    create_space(&store, "secret").await;
    let secret = SpaceId::new("secret");
    store
        .put_space_grant(
            secret.clone(),
            other_id.clone(),
            PutSpaceGrantRequest {
                level: SpaceAccessLevel::Collaborate,
            },
            T0,
        )
        .await
        .unwrap();

    // One Task, message, and Document in the restricted Space; one of each in general.
    let secret_task = submit(&store, "secret-task", {
        let mut def = definition("Phoenix secret task");
        def.space_id = secret.clone();
        def
    })
    .await;
    store
        .claim_task(other_id.clone(), claim(&secret_task), T0)
        .await
        .unwrap();
    let general_task = submit(&store, "general-task", definition("Phoenix general task")).await;
    let secret_message = post_message(
        &store,
        admin.clone(),
        &secret,
        "Phoenix secret message",
        T0 + 1,
    )
    .await;
    let general_message = post_message(
        &store,
        admin.clone(),
        &SpaceId::new("general"),
        "Phoenix general message",
        T0 + 2,
    )
    .await;
    put_doc(&store, "space:secret:board", "Phoenix board", 0, T0 + 3).await;

    // An ordinary Worker sees only readable Spaces and no Documents.
    let visible = store
        .search(worker.clone(), search_request("phoenix", None))
        .await
        .unwrap();
    let ids = visible
        .results
        .iter()
        .map(|hit| (hit.kind, hit.id.as_str()))
        .collect::<Vec<_>>();
    assert!(ids.contains(&(SearchKind::Task, general_task.as_str())));
    assert!(ids.contains(&(SearchKind::Message, general_message.id.as_str())));
    assert!(!ids.contains(&(SearchKind::Task, secret_task.as_str())));
    assert!(!ids.contains(&(SearchKind::Message, secret_message.id.as_str())));
    assert!(!ids.iter().any(|(kind, _)| *kind == SearchKind::Doc));

    assert!(matches!(
        store
            .search(
                worker.clone(),
                search_request("phoenix", Some(SearchKind::Doc))
            )
            .await,
        Err(StoreError::Forbidden)
    ));
    let mut filtered = search_request("phoenix", None);
    filtered.space_id = Some(secret.clone());
    assert!(matches!(
        store.search(worker.clone(), filtered).await,
        Err(StoreError::NotFound)
    ));

    // The Owner-tier Worker and Admin see every indexed family and Space.
    let (owner_id, owner_credential) = pair_as(&store, "2222222222220000").await;
    connect(&store, &owner_id, &[]).await;
    store
        .update_worker_attributes(
            owner_id.clone(),
            WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                ..Default::default()
            },
            T0 + 4,
        )
        .await
        .unwrap();
    let owner = Coordinator::worker(owner_id, &owner_credential);
    for caller in [admin.clone(), owner] {
        let all = store
            .search(caller, search_request("phoenix", None))
            .await
            .unwrap();
        assert!(all
            .results
            .iter()
            .any(|hit| hit.kind == SearchKind::Task && hit.id == secret_task.as_str()));
        assert!(all
            .results
            .iter()
            .any(|hit| hit.kind == SearchKind::Message && hit.id == secret_message.id));
        assert!(all
            .results
            .iter()
            .any(|hit| hit.kind == SearchKind::Doc && hit.id == "space:secret:board"));
        assert_eq!(all.results.len(), 5);
    }

    // A Worker's own claimed Task stays readable after its Space grant is revoked, while
    // that Space's messages and Documents stay concealed.
    store
        .delete_space_grant(secret.clone(), other_id.clone(), T0 + 6)
        .await
        .unwrap();
    let revoked = store
        .search(other.clone(), search_request("phoenix", None))
        .await
        .unwrap();
    let ids = revoked
        .results
        .iter()
        .map(|hit| (hit.kind, hit.id.as_str()))
        .collect::<Vec<_>>();
    assert!(ids.contains(&(SearchKind::Task, secret_task.as_str())));
    assert!(!ids.contains(&(SearchKind::Message, secret_message.id.as_str())));
    assert!(!ids.contains(&(SearchKind::Doc, "space:secret:board")));
}
