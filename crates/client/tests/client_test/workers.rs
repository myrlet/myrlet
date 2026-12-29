use super::*;

#[tokio::test]
async fn worker_update_and_capabilities_use_the_contract_routes() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/workers/:id",
            axum::routing::patch(
                |State(seen): State<SeenPaths>, axum::Json(body): axum::Json<Value>| async move {
                    seen.0.lock().unwrap().push((
                        "PATCH".to_string(),
                        "/v1/workers/0000000000000000".to_string(),
                        Some(body.to_string()),
                    ));
                    Json(json!({
                        "workerId": "0000000000000000",
                        "permissionTier": "owner",
                        "name": "builder",
                        "draining": false
                    }))
                },
            ),
        )
        .route(
            "/v1/capabilities",
            get(|| async {
                Json(json!({
                    "capabilities": [
                        { "name": "docker", "description": "containers", "createdAtMs": 1 }
                    ]
                }))
            })
            .post(|axum::Json(body): axum::Json<Value>| async move {
                Json(json!({ "capability": {
                    "name": body["name"].clone(),
                    "description": body["description"].clone(),
                    "createdAtMs": 2
                }}))
            }),
        )
        .route(
            "/v1/capabilities/:name",
            axum::routing::delete(
                |axum::extract::Path(name): axum::extract::Path<String>| async move {
                    Json(json!({ "name": name, "removed": true }))
                },
            ),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let updated = client
        .update_worker(
            &WorkerId::new("0000000000000000").unwrap(),
            &WorkerUpdateRequest {
                permission_tier: Some(PermissionTier::Owner),
                name: Some("builder".into()),
                draining: Some(true),
            },
        )
        .await
        .unwrap();
    assert_eq!(updated.permission_tier, PermissionTier::Owner);
    assert_eq!(updated.name.as_deref(), Some("builder"));
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "PATCH");
    assert_eq!(recorded.1, "/v1/workers/0000000000000000");
    let body: Value = serde_json::from_str(recorded.2.as_deref().unwrap()).unwrap();
    assert_eq!(body["permissionTier"], "owner");
    assert_eq!(body["name"], "builder");
    assert_eq!(body["draining"], true);
    assert!(body.get("roles").is_none());

    let list = client.list_capabilities().await.unwrap();
    assert_eq!(list.capabilities[0].name, "docker");
    let added = client
        .create_capability(&protocol::CreateCapabilityRequest {
            name: "xcode".into(),
            description: "macOS Xcode".into(),
        })
        .await
        .unwrap();
    assert_eq!(added.capability.name, "xcode");
    let removed = client.remove_capability("xcode").await.unwrap();
    assert_eq!(removed.name, "xcode");
    assert!(removed.removed);
}
