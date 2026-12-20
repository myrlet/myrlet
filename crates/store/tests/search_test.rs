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

use common::task::{claim, definition, submit, submit_at};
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

#[tokio::test]
async fn worker_ordering_is_invariant_to_unreadable_space_rows() {
    let store = HubStore::open_in_memory().unwrap();
    let (worker_id, credential) = enrolled(&store).await;
    let worker = Coordinator::worker(worker_id, &credential);
    let admin = Coordinator::Admin;

    create_space(&store, "secret").await;
    let secret = SpaceId::new("secret");

    // Two readable Tasks with different term frequencies and lengths. Global bm25 uses
    // corpus-wide average length, so hidden `needle` documents can change its relative order.
    let mut newer = definition("needle");
    newer.space_id = SpaceId::new("general");
    let newer_task = submit_at(&store, "visible-newer", newer, T0 + 20).await;
    let older_text =
        "needle needle padding padding padding padding padding padding padding padding";
    let mut older = definition(older_text);
    older.space_id = SpaceId::new("general");
    let older_task = submit_at(&store, "visible-older", older, T0 + 10).await;

    let general = SpaceId::new("general");
    let newer_message = post_message(&store, admin.clone(), &general, "needle", T0 + 30).await;
    let older_message = post_message(&store, admin.clone(), &general, older_text, T0 + 25).await;

    let request = |kind: Option<SearchKind>, limit: usize| SearchRequest {
        query: "needle".to_owned(),
        space_id: None,
        kind,
        limit,
    };
    let before_tasks = store
        .search(worker.clone(), request(Some(SearchKind::Task), 20))
        .await
        .unwrap();
    let before_tasks_limited = store
        .search(worker.clone(), request(Some(SearchKind::Task), 1))
        .await
        .unwrap();
    let before_messages = store
        .search(worker.clone(), request(Some(SearchKind::Message), 20))
        .await
        .unwrap();
    let before_messages_limited = store
        .search(worker.clone(), request(Some(SearchKind::Message), 1))
        .await
        .unwrap();
    let before_all = store
        .search(worker.clone(), request(None, 20))
        .await
        .unwrap();
    assert_eq!(
        before_tasks
            .results
            .iter()
            .map(|hit| hit.id.as_str())
            .collect::<Vec<_>>(),
        vec![newer_task.as_str(), older_task.as_str()]
    );
    assert_eq!(before_tasks_limited.results[0].id, newer_task.as_str());
    assert_eq!(
        before_messages
            .results
            .iter()
            .map(|hit| hit.id.as_str())
            .collect::<Vec<_>>(),
        vec![newer_message.id.as_str(), older_message.id.as_str()]
    );
    assert_eq!(before_messages_limited.results[0].id, newer_message.id);

    // Add many matching rows in a Space the Worker cannot read. These shift the global FTS5
    // corpus statistics, but must not change the Worker's result set, order, or limit cut.
    let hidden_text = format!("{}{}", "needle ".repeat(10), "padding ".repeat(10));
    for index in 0..12 {
        let mut hidden = definition(&hidden_text);
        hidden.space_id = secret.clone();
        submit_at(
            &store,
            &format!("hidden-task-{index}"),
            hidden,
            T0 + 100 + index,
        )
        .await;
        post_message(
            &store,
            admin.clone(),
            &secret,
            &hidden_text,
            T0 + 200 + index,
        )
        .await;
    }
    assert_eq!(
        store
            .search(worker.clone(), request(Some(SearchKind::Task), 20))
            .await
            .unwrap(),
        before_tasks
    );
    assert_eq!(
        store
            .search(worker.clone(), request(Some(SearchKind::Task), 1))
            .await
            .unwrap(),
        before_tasks_limited
    );
    assert_eq!(
        store
            .search(worker.clone(), request(Some(SearchKind::Message), 20))
            .await
            .unwrap(),
        before_messages
    );
    assert_eq!(
        store
            .search(worker.clone(), request(Some(SearchKind::Message), 1))
            .await
            .unwrap(),
        before_messages_limited
    );
    assert_eq!(
        store
            .search(worker.clone(), request(None, 20))
            .await
            .unwrap(),
        before_all
    );
    let admin_with_hidden = store
        .search(admin.clone(), request(Some(SearchKind::Task), 100))
        .await
        .unwrap();
    assert!(
        admin_with_hidden.results.len() > before_tasks.results.len(),
        "fixture must index the hidden rows"
    );

    // Removing the hidden rows also leaves the Worker's results unchanged.
    store
        .execute_test_sql("DELETE FROM messages WHERE space_id = 'secret'".to_owned())
        .await
        .unwrap();
    store
        .execute_test_sql("DELETE FROM tasks WHERE space_id = 'secret'".to_owned())
        .await
        .unwrap();
    assert_eq!(
        store
            .search(worker.clone(), request(Some(SearchKind::Task), 20))
            .await
            .unwrap(),
        before_tasks
    );
    assert_eq!(
        store
            .search(worker.clone(), request(Some(SearchKind::Message), 20))
            .await
            .unwrap(),
        before_messages
    );
    assert_eq!(
        store
            .search(worker.clone(), request(None, 20))
            .await
            .unwrap(),
        before_all
    );
}

#[tokio::test]
async fn prune_vacuum_keeps_search_aligned_and_excludes_inbox_only() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("hub").join("hub.sqlite");
    let store = HubStore::open(&db_path).unwrap();
    let admin = Coordinator::Admin;

    let task = submit_at(
        &store,
        "vacuum-task",
        definition("Needle vacuum task"),
        T0 + 1,
    )
    .await;
    let general = SpaceId::new("general");
    let message = post_message(
        &store,
        admin.clone(),
        &general,
        "Needle vacuum message",
        T0 + 2,
    )
    .await;
    put_doc(&store, "hub:memory", "Needle vacuum document", 0, T0 + 3).await;
    store
        .execute_test_sql(
            "INSERT INTO messages (id, space_id, sender_kind, markdown, in_inbox, visibility, \
             created_at_ms) VALUES ('msg_00000000000000000000000000000002', 'general', 'admin', \
             'Needle inbox only', 1, 'inbox_only', 4)"
                .to_owned(),
        )
        .await
        .unwrap();

    // Simulate rowid renumbering without firing the search triggers, then run retention
    // pruning, which records the pending marker before VACUUM and rebuilds transactionally.
    store
        .execute_test_sql(
            "UPDATE tasks SET rowid = rowid + 100; \
             UPDATE messages SET rowid = rowid + 100; \
             UPDATE documents SET rowid = rowid + 100;"
                .to_owned(),
        )
        .await
        .unwrap();
    store
        .prune(24 * 60 * 60 * 1_000, false, T0 + 31 * 24 * 60 * 60 * 1_000)
        .await
        .unwrap();
    let conn = rusqlite::Connection::open(&db_path).unwrap();
    let pending: i64 = conn
        .query_row(
            "SELECT rebuild_pending FROM search_state WHERE singleton = 1",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(pending, 0, "prune must clear the pending-rebuild marker");
    let leaked: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM message_search WHERE message_search MATCH 'inbox'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        leaked, 0,
        "inbox_only tokens must be absent from the underlying FTS index"
    );

    let tasks = store
        .search(
            admin.clone(),
            search_request("needle", Some(SearchKind::Task)),
        )
        .await
        .unwrap();
    assert_eq!(
        tasks
            .results
            .iter()
            .map(|hit| hit.id.as_str())
            .collect::<Vec<_>>(),
        vec![task.as_str()]
    );
    let messages = store
        .search(
            admin.clone(),
            search_request("needle", Some(SearchKind::Message)),
        )
        .await
        .unwrap();
    assert_eq!(
        messages
            .results
            .iter()
            .map(|hit| hit.id.as_str())
            .collect::<Vec<_>>(),
        vec![message.id.as_str()],
        "a rebuild after VACUUM must not index inbox_only messages"
    );
    let docs = store
        .search(
            admin.clone(),
            search_request("needle", Some(SearchKind::Doc)),
        )
        .await
        .unwrap();
    assert_eq!(docs.results.len(), 1);
    assert_eq!(docs.results[0].id, "hub:memory");
}

#[tokio::test]
async fn embedded_nul_in_a_search_term_is_rejected_as_invalid_input() {
    let store = HubStore::open_in_memory().unwrap();
    let error = store
        .search(
            Coordinator::Admin,
            search_request("a\0b", Some(SearchKind::Task)),
        )
        .await
        .expect_err("NUL must not reach the FTS5 parser");
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error:?}");
    assert!(error.to_string().contains("NUL"), "{error}");
}
