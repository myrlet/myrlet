use super::*;

#[derive(Clone, Default)]
struct Captured(Arc<Mutex<Vec<(String, String)>>>);

async fn create_task(State(captured): State<Captured>, headers: HeaderMap) -> impl IntoResponse {
    let header = |name: &str| {
        headers
            .get(name)
            .and_then(|value| value.to_str().ok())
            .unwrap_or_default()
            .to_string()
    };
    captured
        .0
        .lock()
        .unwrap()
        .push((header("authorization"), header("idempotency-key")));
    Json(json!({ "task": task_receipt(), "eligible": true }))
}

#[tokio::test]
async fn create_task_sends_bearer_and_idempotency_key() {
    let captured = Captured::default();
    let app = Router::new()
        .route("/v1/tasks", post(create_task))
        .with_state(captured.clone());
    let client = admin_client(app).await;
    let def: TaskDefinition =
        serde_json::from_str(r#"{"title":"Verify the build","prompt":"Run the test suite."}"#)
            .unwrap();

    let record = client.create_task("key-1", &def).await.unwrap();
    assert_eq!(record.id, TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
    assert_eq!(
        *captured.0.lock().unwrap(),
        vec![("Bearer admin-token".to_string(), "key-1".to_string())]
    );
}

#[tokio::test]
async fn ownership_and_activity_use_the_task_scoped_routes() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/tasks/:id/owner",
            post(
                |State(seen): State<SeenPaths>, headers: HeaderMap| async move {
                    let key = headers
                        .get("idempotency-key")
                        .and_then(|v| v.to_str().ok())
                        .map(str::to_owned);
                    seen.0.lock().unwrap().push((
                        "POST".to_string(),
                        "/v1/tasks/ABCDEFGHJKMNPQRS/owner".to_string(),
                        key,
                    ));
                    Json(task_receipt())
                },
            ),
        )
        .route(
            "/v1/tasks/:id/activity",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({
                        "taskId": "ABCDEFGHJKMNPQRS",
                        "items": [
                            { "seq": 0, "kind": "message",
                              "data": { "role": "assistant", "status": "completed", "text": "do it" } },
                            { "seq": 1, "kind": "toolCall",
                              "data": { "status": "completed", "name": "Read" } }
                        ],
                        "nextSeq": 2,
                        "truncated": true
                    }))
                },
            ),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let taken = client
        .take_ownership("owner-key", &TaskId::new("ABCDEFGHJKMNPQRS").unwrap())
        .await
        .unwrap();
    assert_eq!(taken.id, TaskId::new("ABCDEFGHJKMNPQRS").unwrap());

    let page = client
        .get_task_activity(&TaskId::new("ABCDEFGHJKMNPQRS").unwrap(), Some(4), Some(10))
        .await
        .unwrap();
    assert_eq!(page.task_id, TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.next_seq, Some(2));
    assert!(page.truncated);

    let requests = seen.0.lock().unwrap().clone();
    assert_eq!(requests.len(), 2);
    assert_eq!(requests[0].0, "POST");
    assert_eq!(requests[0].2.as_deref(), Some("owner-key"));
    assert_eq!(requests[1].0, "GET");
    assert_eq!(
        requests[1].1,
        "/v1/tasks/ABCDEFGHJKMNPQRS/activity?after=4&limit=10"
    );
}

#[tokio::test]
async fn list_tasks_applies_the_hub_path_prefix_once() {
    let app = Router::new().route(
        "/broker/v1/tasks",
        get(|| async {
            Json(json!({"tasks": [], "totalTasks": 0, "truncated": false, "nextCursor": null}))
        }),
    );
    let client = Client::new(format!("{}/broker/", spawn(app).await), "test-token").unwrap();
    let page = client
        .list_tasks(&protocol::TaskListQuery::default())
        .await
        .unwrap();
    assert!(page.tasks.is_empty());
}

#[tokio::test]
async fn list_tasks_builds_a_filtered_cursor_query_and_reads_stats() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/tasks",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({
                        "tasks": [],
                        "totalTasks": 0,
                        "truncated": false,
                        "nextCursor": null
                    }))
                },
            ),
        )
        .route(
            "/v1/stats",
            get(|| async {
                Json(json!({
                    "generatedAtMs": 1,
                    "workers": { "online": 1, "offline": 0, "pendingApproval": 0 },
                    "tasks": { "draft": 0, "held": 0, "queued": 1, "starting": 0, "running": 0,
                               "idle": 0, "closing": 0, "finished": 0, "failed":0, "cancelled": 0 },
                    "totals": { "tasks": 1 },
                    "queued": { "count": 1, "oldestQueuedForMs": 100, "dependencyReady": 1 }
                }))
            }),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let query = protocol::TaskListQuery {
        status: Some(protocol::TaskStatus::Queued),
        space_id: Some(protocol::SpaceId::new("build+ops:prod")),
        claimed_worker_id: Some(WorkerId::new("0000000000000000").unwrap()),
        limit: Some(25),
        cursor: Some("1764070000000:ABCDEFGHJKMNPQRS".into()),
        ..Default::default()
    };
    let page = client.list_tasks(&query).await.unwrap();
    assert!(page.next_cursor.is_none());
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert!(recorded.1.starts_with("/v1/tasks?"), "{}", recorded.1);
    assert!(recorded.1.contains("status=queued"), "{}", recorded.1);
    assert!(
        recorded.1.contains("spaceId=build%2Bops%3Aprod"),
        "`+` and `:` are percent-encoded and stay one filter value: {}",
        recorded.1
    );
    assert!(recorded.1.contains("claimedWorkerId=0000000000000000"));
    assert!(recorded
        .1
        .contains("cursor=1764070000000%3AABCDEFGHJKMNPQRS"));
    assert!(recorded.1.contains("limit=25"));

    let overview = client.stats().await.unwrap();
    assert_eq!(overview.workers.online, 1);
    assert_eq!(overview.tasks.queued, 1);
    assert_eq!(overview.queued.dependency_ready, 1);
}
