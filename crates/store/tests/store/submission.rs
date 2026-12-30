//! Task submission, mutable edits, bundle import, and list reads.

use crate::support::*;

#[tokio::test]
async fn submission_authorizes_ready_tasks_and_holds_blocked_ones() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    assert_eq!(root.status, TaskStatus::Queued);

    let first = submit(&store, "a", child("a", &root.id)).await;
    assert_eq!(first.status, TaskStatus::Queued, "no prerequisites yet");

    let mut blocked_definition = child("b", &root.id);
    blocked_definition.dependencies = vec![protocol::Dependency::finished(first.id.clone())];
    let blocked = submit(&store, "b", blocked_definition).await;
    assert_eq!(blocked.status, TaskStatus::Held);
    assert_eq!(blocked.blocked_by.len(), 1);
    assert_eq!(blocked.blocked_by[0].task_id, first.id);
    assert_eq!(blocked.blocked_by[0].status, TaskStatus::Queued);
}

#[tokio::test]
async fn idempotency_is_scoped_to_the_effective_caller() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let (_, other_token) = enrolled_other(&store).await;
    promote(&store, other()).await;

    // Same caller, same key, same request replays the original Task.
    let (first, _, replay) = store
        .create_task(
            "shared".into(),
            definition("one"),
            Coordinator::worker(worker(), &token),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    let (again, _, replay) = store
        .create_task(
            "shared".into(),
            definition("one"),
            Coordinator::worker(worker(), &token),
            T0,
        )
        .await
        .unwrap();
    assert!(replay);
    assert_eq!(again.id, first.id);

    // A different Owner reusing the key must NOT receive the first caller's cached success:
    // its own submission is a distinct, performed operation with a new Task.
    let (other_task, _, replay) = store
        .create_task(
            "shared".into(),
            definition("one"),
            Coordinator::worker(other(), &other_token),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay, "another caller's key reuse is not a replay");
    assert_ne!(other_task.id, first.id);
    assert_eq!(other_task.owner_worker_id, Some(other()));

    // The in-process Admin principal is a distinct caller from every Worker too.
    let (admin_task, _, replay) = store
        .create_task(
            "shared".into(),
            definition("one"),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    assert_ne!(admin_task.id, first.id);
    assert_eq!(admin_task.owner_worker_id, None);

    // Two CLI credential scopes do not share receipts, and a miss does not fall back to the
    // historical `admin` caller written above.
    let scope_a = store::access::Coordinator::admin_scope("adm_a");
    let (a_task, _, replay) = store
        .create_task("shared".into(), definition("one"), scope_a.clone(), T0)
        .await
        .unwrap();
    assert!(
        !replay,
        "credential scope must not replay the shared admin row"
    );
    assert_ne!(a_task.id, admin_task.id);
    assert!(a_task.owner_worker_id.is_none());
    let (a_again, _, replay) = store
        .create_task("shared".into(), definition("one"), scope_a, T0)
        .await
        .unwrap();
    assert!(replay);
    assert_eq!(a_again.id, a_task.id);

    let (b_task, _, replay) = store
        .create_task(
            "shared".into(),
            definition("other"),
            store::access::Coordinator::admin_scope("adm_b"),
            T0,
        )
        .await
        .unwrap();
    assert!(
        !replay,
        "a second credential with a different body performs its own write"
    );
    assert_ne!(b_task.id, a_task.id);
    let conflict = store
        .create_task(
            "shared".into(),
            definition("other"),
            store::access::Coordinator::admin_scope("adm_a"),
            T0,
        )
        .await;
    assert!(matches!(conflict, Err(StoreError::IdempotencyConflict)));
}

#[tokio::test]
async fn an_unclaimed_task_accepts_edits_to_any_mutable_field() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let root = submit(&store, "root", definition("root")).await;
    let request: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "title": "renamed",
        "prompt": "a sharper prompt",
        "tags": ["urgent"],
        "execution": { "timeoutSeconds": 120 },
    }))
    .unwrap();
    store
        .update_task(
            "edit".into(),
            root.id.clone(),
            request,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let edited = store.get_task(root.id.clone()).await.unwrap();
    assert_eq!(edited.task.title, "renamed");
    assert_eq!(edited.task.prompt, "a sharper prompt");
    assert_eq!(edited.task.tags, vec!["urgent".to_string()]);
    assert_eq!(edited.task.execution.timeout_seconds, Some(120));
    assert_eq!(edited.task.parent_task_id, None, "parent stays unchanged");
}

/// The dedicated Task columns are the single authoritative source for `title`, `spaceId`,
/// `parentTaskId`, `sourceTaskId`, and dependency edges. The stored JSON never duplicates
/// them, while full records, summaries, and queued scans still reconstruct the complete
/// definition after submit and edit.
#[tokio::test]
async fn task_definition_round_trips_without_column_dual_write() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = dir.path().join("hub.sqlite");
    let store = HubStore::open(&path).unwrap();
    let root = submit(&store, "root", definition("root title")).await;

    let mut child_definition = child("child title", &root.id);
    child_definition.prompt = "child prompt".into();
    child_definition.source_task_id = Some(root.id.clone());
    child_definition.tags = vec!["urgent".into()];
    let child_id = submit(&store, "child", child_definition).await.id;

    let raw_definition = || {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.query_row(
            "SELECT definition_json FROM tasks WHERE id = ?1",
            [child_id.as_str()],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
    };
    let value: serde_json::Value = serde_json::from_str(&raw_definition()).unwrap();
    for duplicated in [
        "title",
        "spaceId",
        "parentTaskId",
        "sourceTaskId",
        "dependencies",
    ] {
        assert!(
            value.get(duplicated).is_none(),
            "stored definition must not duplicate column-backed {duplicated}: {value}"
        );
    }
    assert_eq!(value["prompt"], "child prompt");
    assert_eq!(value["tags"][0], "urgent");

    let record = store.get_task(child_id.clone()).await.unwrap();
    assert_eq!(record.task.title, "child title");
    assert_eq!(record.task.parent_task_id, Some(root.id.clone()));
    assert_eq!(record.task.source_task_id, Some(root.id.clone()));
    assert_eq!(record.task.space_id, protocol::SpaceId::new("general"));
    assert_eq!(record.task.prompt, "child prompt");

    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), 100, T0)
        .await
        .unwrap();
    let summary = snapshot
        .tasks
        .iter()
        .find(|task| task.id == child_id)
        .unwrap();
    assert_eq!(summary.title, "child title");
    assert_eq!(summary.parent_task_id, Some(root.id.clone()));
    assert_eq!(summary.source_task_id, Some(root.id.clone()));
    let queued = store.list_queued_tasks(None, 100).await.unwrap();
    let (_, queued_definition) = queued.tasks.iter().find(|(id, _)| *id == child_id).unwrap();
    assert_eq!(queued_definition.title, "child title");
    assert_eq!(queued_definition.parent_task_id, Some(root.id.clone()));
    assert_eq!(queued_definition.source_task_id, Some(root.id.clone()));

    let request: PendingTaskUpdate = serde_json::from_value(serde_json::json!({
        "title": "renamed",
        "prompt": "edited prompt"
    }))
    .unwrap();
    store
        .update_task(
            "edit".into(),
            child_id.clone(),
            request,
            store::access::Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    let value: serde_json::Value = serde_json::from_str(&raw_definition()).unwrap();
    assert!(value.get("title").is_none());
    assert_eq!(value["prompt"], "edited prompt");
    let conn = rusqlite::Connection::open(&path).unwrap();
    let stored_title: String = conn
        .query_row(
            "SELECT title FROM tasks WHERE id = ?1",
            [child_id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(stored_title, "renamed");
    let edited = store.get_task(child_id).await.unwrap();
    assert_eq!(edited.task.title, "renamed");
    assert_eq!(edited.task.prompt, "edited prompt");
    assert_eq!(edited.task.parent_task_id, Some(root.id));
}

#[tokio::test]
async fn an_unlisted_required_capability_is_rejected_on_submission() {
    let store = HubStore::open_in_memory().unwrap();
    let demanding: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "needs gpu",
        "prompt": "p",
        "routing": { "requiredCapabilities": ["gpu"] },
    }))
    .unwrap();
    let refused = store
        .create_task(
            "gpu".into(),
            demanding,
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
}

#[tokio::test]
async fn an_unmet_listed_capability_keeps_the_task_queued() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let demanding: TaskDefinition = serde_json::from_value(serde_json::json!({
        "title": "needs both",
        "prompt": "p",
        "routing": { "requiredCapabilities": ["shell", "gpu"] },
    }))
    .unwrap();
    let request: protocol::CreateCapabilityRequest = serde_json::from_value(
        serde_json::json!({ "name": "gpu", "description": "test capability" }),
    )
    .unwrap();
    store.add_capability(request, T0).await.unwrap();
    let record = submit(&store, "cap", demanding).await;
    let unmet = store.claim_task(worker(), claim(&record.id), T0).await;
    assert!(matches!(unmet, Err(StoreError::InvalidTransition)));
    assert_eq!(
        store.get_task(record.id).await.unwrap().status,
        TaskStatus::Queued
    );
}

#[tokio::test]
async fn a_retrying_task_must_reference_an_existing_source() {
    let store = HubStore::open_in_memory().unwrap();
    let mut dangling = definition("dangling source");
    dangling.source_task_id = Some(TaskId::new("DDDD000000000001").unwrap());
    let refused = store
        .create_task(
            "dangling".into(),
            dangling,
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(refused, Err(StoreError::InvalidInput(_))));
    assert!(
        store
            .get_task(TaskId::new("DDDD000000000001").unwrap())
            .await
            .is_err(),
        "the refused submission persisted nothing"
    );

    let bad_bundle: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [{ "title": "retry", "prompt": "p", "sourceTaskId": "DDDD000000000001" }]
    }))
    .unwrap();
    let refused_bundle = store
        .import_bundle(
            "dangling-bundle".into(),
            bad_bundle,
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(refused_bundle, Err(StoreError::InvalidInput(_))));

    // A stored source makes the retry a new Task that never touches the source.
    let source = submit(&store, "source", definition("source")).await;
    let mut retry = definition("retry");
    retry.source_task_id = Some(source.id.clone());
    let created = submit(&store, "retry", retry).await;
    assert_ne!(created.id, source.id);
    assert_eq!(created.task.source_task_id, Some(source.id.clone()));
    assert_eq!(created.status, TaskStatus::Queued);
    assert_eq!(
        store.get_task(source.id).await.unwrap().status,
        TaskStatus::Queued,
        "a business retry never cancels or replaces its source"
    );
}

#[tokio::test]
async fn bundle_import_is_atomic_and_authorizes_within_one_transaction() {
    let store = HubStore::open_in_memory().unwrap();
    let (response, events, replay) = store
        .import_bundle(
            "bundle".into(),
            bundle_request(),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert!(events.len() >= 3 && !replay);
    let root = response.client_ref_to_task_id["root"].clone();
    let first = response.client_ref_to_task_id["a"].clone();
    let second = response.client_ref_to_task_id["b"].clone();
    assert_eq!(
        response.eligible_task_ids,
        vec![root.clone(), first.clone()],
        "b waits on a"
    );
    let blocked = store.get_task(second.clone()).await.unwrap();
    assert_eq!((blocked.depth, blocked.status), (2, TaskStatus::Held));
    assert_eq!(
        blocked.task.dependencies,
        vec![protocol::Dependency::finished(first)]
    );
    let (replayed, events, replay) = store
        .import_bundle(
            "bundle".into(),
            bundle_request(),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert!(replay && events.is_empty());
    assert_eq!(replayed.client_ref_to_task_id["b"], blocked.id);
    let bad: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [{ "title": "orphan", "prompt": "p", "parentTaskId": "DDDD000000000001" }]
    }))
    .unwrap();
    let failed = store
        .import_bundle(
            "bundle-bad".into(),
            bad,
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(failed, Err(StoreError::NotFound)));
    let snapshot = store
        .list_snapshot(HashSet::new(), Default::default(), 100, T0)
        .await
        .unwrap();
    assert_eq!((snapshot.total_tasks, snapshot.tasks.len() as u64), (3, 3));
}

/// A dependent listed before its dependency target imports successfully; receipts stay in
/// request order even though the prerequisite Task row is inserted later.
#[tokio::test]
async fn bundle_import_allows_dependent_before_dependency_and_preserves_receipt_order() {
    let store = HubStore::open_in_memory().unwrap();
    let request: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "root", "title": "root", "prompt": "p" },
            { "clientRef": "dependent", "title": "dependent", "prompt": "p",
              "parentTaskId": "root",
              "dependencies": [{"taskId": "prerequisite"}] },
            { "clientRef": "prerequisite", "title": "prerequisite", "prompt": "p",
              "parentTaskId": "root" }
        ]
    }))
    .unwrap();
    let (response, _, replay) = store
        .import_bundle(
            "dependent-first".into(),
            request,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);

    let root = response.client_ref_to_task_id["root"].clone();
    let dependent = response.client_ref_to_task_id["dependent"].clone();
    let prerequisite = response.client_ref_to_task_id["prerequisite"].clone();
    let receipt_ids: Vec<_> = response.tasks.iter().map(|task| task.id.clone()).collect();
    assert_eq!(
        receipt_ids,
        vec![root.clone(), dependent.clone(), prerequisite.clone()]
    );
    assert_eq!(response.eligible_task_ids, vec![root, prerequisite.clone()]);

    let imported = store.get_task(dependent).await.unwrap();
    assert_eq!(imported.status, TaskStatus::Held);
    assert_eq!(
        imported.task.dependencies,
        vec![protocol::Dependency::finished(prerequisite)]
    );
}

#[tokio::test]
async fn submission_is_idempotent_and_conflicting_reuse_is_refused() {
    let store = HubStore::open_in_memory().unwrap();
    let first = store
        .create_task(
            "same-key".into(),
            definition("one"),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap()
        .0;
    let (replayed, event, replay) = store
        .create_task(
            "same-key".into(),
            definition("one"),
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert!(replay && event.is_empty());
    assert_eq!(replayed.id, first.id);
    let conflict = store
        .create_task(
            "same-key".into(),
            definition("two"),
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(conflict, Err(StoreError::IdempotencyConflict)));
}

#[tokio::test]
async fn reads_expose_blockers_and_claimability() {
    let store = HubStore::open_in_memory().unwrap();
    let root = submit(&store, "root", definition("root")).await;
    let first = submit(&store, "a", child("a", &root.id)).await;
    let mut blocked_definition = child("b", &root.id);
    blocked_definition.dependencies = vec![protocol::Dependency::finished(first.id.clone())];
    let blocked = submit(&store, "b", blocked_definition).await;

    let ready = store.task_eligibility(first.id.clone()).await.unwrap();
    assert!(ready.claimable);
    let waiting = store.task_eligibility(blocked.id.clone()).await.unwrap();
    assert!(!waiting.claimable);
    assert_eq!(waiting.blocked_by[0].task_id, first.id);

    let page = store.list_tasks(list_limit(100)).await.unwrap();
    assert_eq!(page.tasks.len(), 3);
    assert!(page.tasks.iter().any(|task| !task.blocked_by.is_empty()));
}

#[tokio::test]
async fn task_list_total_stays_constant_across_pages() {
    let store = HubStore::open_in_memory().unwrap();
    let mut created = 0;
    for index in 0..10 {
        submit(&store, &format!("page{index}"), definition("p")).await;
        created += 1;
    }
    // `created_at_ms` is identical (the helper uses a fixed T0), so ordering is by id.
    let mut cursor: Option<String> = None;
    let mut seen: Vec<String> = Vec::new();
    let mut totals = Vec::new();
    loop {
        let page = store
            .list_tasks(protocol::TaskListQuery {
                limit: Some(3),
                cursor: cursor.clone(),
                ..Default::default()
            })
            .await
            .unwrap();
        totals.push(page.total_tasks);
        seen.extend(page.tasks.iter().map(|task| task.id.to_string()));
        match page.next_cursor {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    assert_eq!(created, 10);
    // totalTasks is the count of matching Tasks, not the remainder after the cursor.
    assert!(
        totals.iter().all(|total| *total == 10),
        "totalTasks must not shrink across pages: {totals:?}"
    );
    assert_eq!(seen.len(), 10, "every Task appears exactly once");
    let unique: std::collections::HashSet<&String> = seen.iter().collect();
    assert_eq!(unique.len(), 10, "no Task repeats across pages");
}

#[tokio::test]
async fn bundle_rejects_a_client_ref_that_shadows_a_stored_task_id() {
    let store = HubStore::open_in_memory().unwrap();
    let existing = submit(&store, "existing", definition("existing")).await;
    let mut alias = definition("shadow");
    alias.client_ref = Some(existing.id.as_str().to_owned());
    let request: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [alias, definition("other")],
    }))
    .unwrap();
    let result = store
        .import_bundle(
            "shadow".into(),
            request,
            store::access::Coordinator::admin(),
            T0,
        )
        .await;
    assert!(matches!(result, Err(StoreError::InvalidInput(_))));
    assert!(store.get_task(existing.id).await.is_ok());
}

/// Bundle import carries the completion policy of each Task definition.
#[tokio::test]
async fn bundle_import_preserves_the_completion_policy() {
    let store = HubStore::open_in_memory().unwrap();
    let request: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "auto", "title": "auto", "prompt": "p" },
            { "clientRef": "manual", "title": "manual", "prompt": "p",
              "execution": { "completionPolicy": "manual" } },
        ]
    }))
    .unwrap();
    let (response, _, _) = store
        .import_bundle(
            "bundle".into(),
            request,
            store::access::Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    let auto = store
        .get_task(response.client_ref_to_task_id["auto"].clone())
        .await
        .unwrap();
    let manual = store
        .get_task(response.client_ref_to_task_id["manual"].clone())
        .await
        .unwrap();
    assert_eq!(
        auto.task.execution.completion_policy,
        protocol::CompletionPolicy::Auto
    );
    assert_eq!(
        manual.task.execution.completion_policy,
        protocol::CompletionPolicy::Manual
    );
}

#[tokio::test]
async fn bundle_import_resolves_handle_and_client_ref_dependencies() {
    let store = HubStore::open_in_memory().unwrap();
    store
        .create_space(
            protocol::CreateSpaceRequest {
                id: protocol::SpaceId::new("ops"),
                name: "Ops".into(),
            },
            T0,
        )
        .await
        .unwrap();
    let request: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [
            {
                "clientRef": "deploy", "handle": "deploy", "title": "Deploy", "prompt": "p",
                "dependencies": [
                    {"taskId": "@build"},
                    {"taskId": "verify", "condition": "idle"}
                ]
            },
            { "clientRef": "build", "handle": "build", "title": "Build", "prompt": "p" },
            {
                "clientRef": "verify", "handle": "verify", "title": "Verify", "prompt": "p",
                "dependencies": [{"taskId": "@build"}]
            },
            {
                "clientRef": "shared-general", "handle": "shared", "title": "General",
                "prompt": "p"
            },
            {
                "clientRef": "shared-ops", "handle": "shared", "title": "Ops",
                "prompt": "p", "spaceId": "ops"
            },
            {
                "clientRef": "scoped", "title": "Scoped", "prompt": "p",
                "dependencies": [{"taskId": "@shared"}]
            }
        ]
    }))
    .unwrap();
    let (response, _, replay) = store
        .import_bundle(
            "handle-dependencies".into(),
            request,
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap();
    assert!(!replay);
    let build = response.client_ref_to_task_id["build"].clone();
    let verify = response.client_ref_to_task_id["verify"].clone();
    let deploy = response.client_ref_to_task_id["deploy"].clone();
    assert_eq!(
        response.eligible_task_ids,
        vec![
            build.clone(),
            response.client_ref_to_task_id["shared-general"].clone(),
            response.client_ref_to_task_id["shared-ops"].clone()
        ]
    );

    let deploy_task = store.get_task(deploy).await.unwrap();
    assert_eq!(deploy_task.status, TaskStatus::Held);
    let mut actual = deploy_task.task.dependencies.clone();
    actual.sort();
    let mut expected = vec![
        protocol::Dependency::finished(build.clone()),
        protocol::Dependency::idle(verify.clone()),
    ];
    expected.sort();
    assert_eq!(actual, expected);
    let verify_task = store.get_task(verify).await.unwrap();
    assert_eq!(
        verify_task.task.dependencies,
        vec![protocol::Dependency::finished(build)]
    );
    let scoped = store
        .get_task(response.client_ref_to_task_id["scoped"].clone())
        .await
        .unwrap();
    assert_eq!(
        scoped.task.dependencies,
        vec![protocol::Dependency::finished(
            response.client_ref_to_task_id["shared-general"].clone()
        )],
        "@handle resolves within the source Task's Space"
    );
}

#[tokio::test]
async fn bundle_import_rejects_resolved_dependency_cycles_and_duplicates() {
    let store = HubStore::open_in_memory().unwrap();
    let cyclic: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "a", "handle": "a", "title": "A", "prompt": "p",
              "dependencies": [{"taskId": "@b"}] },
            { "clientRef": "b", "handle": "b", "title": "B", "prompt": "p",
              "dependencies": [{"taskId": "@a"}] }
        ]
    }))
    .unwrap();
    assert_eq!(cyclic.validate(), Ok(()));
    let error = store
        .import_bundle("handle-cycle".into(), cyclic, Coordinator::admin(), T0)
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error}");
    assert_eq!(
        store.list_tasks(list_limit(100)).await.unwrap().total_tasks,
        0
    );

    let duplicate: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "dependency", "handle": "dependency", "title": "D", "prompt": "p" },
            { "clientRef": "dependent", "title": "T", "prompt": "p",
              "dependencies": [
                  {"taskId": "dependency"},
                  {"taskId": "@dependency"}
              ] }
        ]
    }))
    .unwrap();
    let error = store
        .import_bundle(
            "duplicate-resolved-dependency".into(),
            duplicate,
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error}");
    assert_eq!(
        store.list_tasks(list_limit(100)).await.unwrap().total_tasks,
        0
    );
}

#[tokio::test]
async fn bundle_import_rejects_a_three_task_handle_cycle_without_writing() {
    let store = HubStore::open_in_memory().unwrap();
    let cyclic: TaskBundleImportRequest = serde_json::from_value(serde_json::json!({
        "tasks": [
            { "clientRef": "a", "handle": "a", "title": "A", "prompt": "p",
              "dependencies": [{"taskId": "@c"}] },
            { "clientRef": "b", "handle": "b", "title": "B", "prompt": "p",
              "dependencies": [{"taskId": "@a"}] },
            { "clientRef": "c", "handle": "c", "title": "C", "prompt": "p",
              "dependencies": [{"taskId": "@b"}] }
        ]
    }))
    .unwrap();
    assert_eq!(
        cyclic.validate(),
        Ok(()),
        "handles resolve inside the Hub transaction, after protocol validation"
    );
    let error = store
        .import_bundle(
            "handle-cycle-three".into(),
            cyclic,
            Coordinator::admin(),
            T0,
        )
        .await
        .unwrap_err();
    assert!(matches!(error, StoreError::InvalidInput(_)), "{error}");
    assert_eq!(
        store.list_tasks(list_limit(100)).await.unwrap().total_tasks,
        0
    );
}

/// Task priority lives in its dedicated `tasks.priority` column (numeric rank), round-trips
/// into records, summaries and queued definitions, and is editable while unclaimed.
#[tokio::test]
async fn priority_is_a_dedicated_column_editable_while_unclaimed() {
    let dir = tempfile::tempdir().unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let path = dir.path().join("hub.sqlite");
    let store = HubStore::open(&path).unwrap();

    let mut def = definition("prioritized");
    def.priority = protocol::TaskPriority::High;
    let id = submit(&store, "priority", def).await.id;

    let conn = rusqlite::Connection::open(&path).unwrap();
    let (rank, definition_json): (i64, String) = conn
        .query_row(
            "SELECT priority, definition_json FROM tasks WHERE id = ?1",
            [id.as_str()],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(rank, protocol::TaskPriority::High.rank());
    let value: serde_json::Value = serde_json::from_str(&definition_json).unwrap();
    assert!(
        value.get("priority").is_none(),
        "priority is not duplicated in the JSON payload: {value}"
    );
    drop(conn);

    let record = store.get_task(id.clone()).await.unwrap();
    assert_eq!(record.task.priority, protocol::TaskPriority::High);
    let listed = store.list_tasks(list_limit(10)).await.unwrap();
    let summary = listed.tasks.iter().find(|task| task.id == id).unwrap();
    assert_eq!(summary.priority, protocol::TaskPriority::High);
    let queued = store.list_queued_tasks(None, 10).await.unwrap();
    let (_, queued_definition) = queued
        .tasks
        .iter()
        .find(|(task_id, _)| *task_id == id)
        .unwrap();
    assert_eq!(queued_definition.priority, protocol::TaskPriority::High);

    // Editable while unclaimed.
    let update: PendingTaskUpdate =
        serde_json::from_value(serde_json::json!({ "priority": "low" })).unwrap();
    store
        .update_task(
            "reprioritize".into(),
            id.clone(),
            update,
            Coordinator::admin(),
            T0 + 1,
        )
        .await
        .unwrap();
    let edited = store.get_task(id.clone()).await.unwrap();
    assert_eq!(edited.task.priority, protocol::TaskPriority::Low);
    let conn = rusqlite::Connection::open(&path).unwrap();
    let rank: i64 = conn
        .query_row(
            "SELECT priority FROM tasks WHERE id = ?1",
            [id.as_str()],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rank, protocol::TaskPriority::Low.rank());
}
