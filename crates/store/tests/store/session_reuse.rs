//! Session reuse authorization resolved by the claim transaction.

use crate::support::*;

use myrlet_protocol::ExecutorKind;

/// A definition whose `execution.preferredSessionId` is `session_id`.
fn with_preference(title: &str, session_id: &str) -> TaskDefinition {
    let mut definition = definition(title);
    definition.execution.preferred_session_id = Some(session_id.into());
    definition
}

/// Submit, claim, and report one run that used `session_id` on `kind`.
async fn run_with_session(
    store: &HubStore,
    key: &str,
    definition: TaskDefinition,
    owner: Option<CoordinationCredential>,
    kind: ExecutorKind,
    session_id: &str,
    claimed_at_ms: i64,
) -> TaskRecord {
    let record = submit_as(store, key, definition, owner).await;
    store
        .claim_task(worker(), claim(&record.id), claimed_at_ms)
        .await
        .unwrap();
    let run = RunRecord {
        executor_kind: kind,
        model: None,
        session_id: Some(session_id.into()),
        started_at_ms: Some(claimed_at_ms),
        ended_at_ms: Some(claimed_at_ms + 10),
        usage: None,
    };
    store
        .record_activity(
            worker(),
            record.id.clone(),
            ActivityUploadRequest {
                run: Some(run),
                items: Vec::new(),
                summary: None,
            },
            claimed_at_ms + 20,
        )
        .await
        .unwrap();
    record
}

#[tokio::test]
async fn an_admin_owned_task_reuses_the_latest_matching_run_on_this_worker() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    let earlier = run_with_session(
        &store,
        "source-earlier",
        with_preference("earlier", "sess_shared"),
        None,
        ExecutorKind::Claude,
        "sess_shared",
        T0,
    )
    .await;
    let latest = run_with_session(
        &store,
        "source-latest",
        with_preference("latest", "sess_shared"),
        None,
        ExecutorKind::Claude,
        "sess_shared",
        T0 + 1_000,
    )
    .await;

    let next = submit(&store, "next", with_preference("next", "sess_shared")).await;
    let (response, _) = store
        .claim_task(worker(), claim(&next.id), T0 + 2_000)
        .await
        .unwrap();
    let reuse = response.session_reuse.expect("authorized reuse");
    assert_eq!(reuse.session_id, "sess_shared");
    assert_eq!(
        reuse.session_source_task_id, latest.id,
        "the most recently claimed matching run wins, not the earliest"
    );
    assert_ne!(reuse.session_source_task_id, earlier.id);

    // A replayed claim recomputes the same answer from committed state.
    let (replayed, event) = store
        .claim_task(worker(), claim(&next.id), T0 + 2_000)
        .await
        .unwrap();
    assert!(event.is_none());
    assert_eq!(
        replayed
            .session_reuse
            .map(|reuse| reuse.session_source_task_id),
        Some(latest.id)
    );
}

#[tokio::test]
async fn a_worker_owned_task_needs_the_owner_to_own_the_source_run() {
    let store = HubStore::open_in_memory().unwrap();
    let (_, token) = enrolled(&store).await;
    promote(&store, worker()).await;
    let credential = || Some(CoordinationCredential::new(worker(), &token));

    let source = run_with_session(
        &store,
        "owned-source",
        with_preference("owned source", "sess_owned"),
        credential(),
        ExecutorKind::Claude,
        "sess_owned",
        T0,
    )
    .await;
    let next = submit_as(
        &store,
        "owned-next",
        with_preference("owned next", "sess_owned"),
        credential(),
    )
    .await;
    let (response, _) = store
        .claim_task(worker(), claim(&next.id), T0 + 100)
        .await
        .unwrap();
    let reuse = response.session_reuse.expect("owner may reuse its own run");
    assert_eq!(reuse.session_source_task_id, source.id);

    // An unrelated owner is refused even though the Server-side Authorization check ran on
    // the same Worker and kind: the new Task's owner does not own the source Task.
    let (_, other_token) = enrolled_other(&store).await;
    promote(&store, other()).await;
    let unrelated = submit_as(
        &store,
        "unrelated-next",
        with_preference("unrelated next", "sess_owned"),
        Some(CoordinationCredential::new(other(), &other_token)),
    )
    .await;
    let (response, _) = store
        .claim_task(worker(), claim(&unrelated.id), T0 + 200)
        .await
        .unwrap();
    assert!(
        response.session_reuse.is_none(),
        "an unrelated owner must not be told an authorized Session exists"
    );
}

#[tokio::test]
async fn a_source_run_on_another_worker_or_kind_never_authorizes_reuse() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    // Same session ID, but reported under a different Executor kind.
    run_with_session(
        &store,
        "codex-source",
        with_preference("codex source", "sess_kind"),
        None,
        ExecutorKind::Codex,
        "sess_kind",
        T0,
    )
    .await;
    let next = submit(
        &store,
        "claude-next",
        with_preference("claude next", "sess_kind"),
    )
    .await;
    let (response, _) = store
        .claim_task(worker(), claim(&next.id), T0 + 100)
        .await
        .unwrap();
    assert!(
        response.session_reuse.is_none(),
        "the claim resolved claude, so a codex run does not match"
    );

    // Same ID and kind, but the run happened on a different Worker.
    let (_, other_token) = enrolled_other(&store).await;
    store
        .record_inventory(other(), inventory(&["shell"], 1), T0)
        .await
        .unwrap();
    store.approve_worker(other(), T0).await.unwrap();
    let other_source = submit(&store, "other-source", with_preference("other", "sess_w")).await;
    store
        .claim_task(other(), claim(&other_source.id), T0)
        .await
        .unwrap();
    let run = RunRecord {
        executor_kind: ExecutorKind::Claude,
        model: None,
        session_id: Some("sess_w".into()),
        started_at_ms: Some(T0),
        ended_at_ms: Some(T0 + 5),
        usage: None,
    };
    store
        .record_activity(
            other(),
            other_source.id.clone(),
            ActivityUploadRequest {
                run: Some(run),
                items: Vec::new(),
                summary: None,
            },
            T0 + 10,
        )
        .await
        .unwrap();
    let _ = other_token;

    let next = submit(
        &store,
        "worker-next",
        with_preference("worker next", "sess_w"),
    )
    .await;
    let (response, _) = store
        .claim_task(worker(), claim(&next.id), T0 + 200)
        .await
        .unwrap();
    assert!(
        response.session_reuse.is_none(),
        "another Worker's run is not a local source"
    );
}

#[tokio::test]
async fn a_task_cannot_authorize_its_own_session() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    // The Task is already claimed with its own preference; a re-claim is a replay, and the
    // replay recomputes authorization without ever treating the Task itself as a source.
    let record = run_with_session(
        &store,
        "self",
        with_preference("self", "sess_self"),
        None,
        ExecutorKind::Claude,
        "sess_self",
        T0,
    )
    .await;
    let (replayed, _) = store
        .claim_task(worker(), claim(&record.id), T0)
        .await
        .unwrap();
    assert!(
        replayed.session_reuse.is_none(),
        "a Task's own run is excluded from its source search"
    );
}

#[tokio::test]
async fn submission_rejects_an_invalid_session_preference() {
    let store = HubStore::open_in_memory().unwrap();
    let _ = enrolled(&store).await;
    for invalid in ["", "-flag", "a/b", "a b", "..", "\n"] {
        let refused = store
            .create_task(
                format!("invalid-{invalid}"),
                with_preference("invalid", invalid),
                None,
                T0,
            )
            .await;
        assert!(
            matches!(refused, Err(StoreError::InvalidInput(_))),
            "submission of {invalid:?} must be refused: {refused:?}"
        );
    }
}
