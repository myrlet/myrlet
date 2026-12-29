use super::*;

fn prompt_value(id: &str) -> Value {
    json!({
        "id": id,
        "name": "myrlet",
        "text": "Review safely.",
        "isDefault": true,
        "createdAtMs": 1,
        "updatedAtMs": 2
    })
}

/// Prompt operations validate the Prompt ID against the scope rule before building a URL,
/// so a malformed scope never sends a request that could target a different resource.
#[tokio::test]
async fn prompt_ids_are_validated_before_any_request() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route("/v1/prompts/:id", any(record_prompt_request))
        .with_state(seen.clone());
    let client = admin_client(app).await;
    let invalid = || {
        Err(ClientError::InvalidArgument(
            protocol::PROMPT_ID_RULE.to_string(),
        ))
    };
    let long_key = "k".repeat(protocol::MAX_PROMPT_KEY_CHARS + 1);

    for id in [
        "review?x",
        "review#fragment",
        "review/x",
        "review:x",
        "Review",
        "-review",
        "space",
        "worker",
        long_key.as_str(),
        "a/b",
        "..",
        "%2e%2e",
        "hub?x=1",
        "space:",
        "space:..",
        "worker:not-a-worker",
        "prompt:hub",
    ] {
        assert_eq!(
            client.get_prompt(id).await.map(|_| ()),
            invalid(),
            "prompt read {id:?}"
        );
        assert_eq!(
            client
                .put_prompt(id, &protocol::PutPromptRequest { text: "ok".into() })
                .await
                .map(|_| ()),
            invalid(),
            "prompt write {id:?}"
        );
        assert_eq!(
            client.delete_prompt(id).await.map(|_| ()),
            invalid(),
            "prompt delete {id:?}"
        );
    }

    assert!(
        seen.0.lock().unwrap().is_empty(),
        "validation must reject before any request is sent"
    );
}

async fn record_prompt_request(
    State(seen): State<SeenPaths>,
    method: axum::http::Method,
    uri: axum::http::Uri,
    body: Option<axum::Json<Value>>,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let body = body.map(|axum::Json(value)| value.to_string());
    seen.0
        .lock()
        .unwrap()
        .push((method.to_string(), uri.to_string(), body));
    if method == axum::http::Method::DELETE {
        Json(json!({ "id": "hub", "removed": true })).into_response()
    } else {
        Json(prompt_value("hub")).into_response()
    }
}

/// Prompt CRUD uses the canonical id path and sends the exact request body.
#[tokio::test]
async fn prompt_crud_uses_the_canonical_routes() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/prompts",
            get(|| async {
                Json(json!({ "prompts": [{
                    "id": "hub", "name": "myrlet", "byteLength": 14,
                    "isDefault": true,
                    "createdAtMs": 1, "updatedAtMs": 2
                }] }))
            }),
        )
        .route(
            "/v1/prompts/:id",
            get(record_prompt_request)
                .put(record_prompt_request)
                .delete(record_prompt_request),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let list = client.list_prompts().await.unwrap();
    assert_eq!(list.prompts[0].id, "hub");
    assert_eq!(list.prompts[0].byte_length, 14);
    assert!(list.prompts[0].is_default);

    let prompt = client.get_prompt("space:build+ops:prod").await.unwrap();
    assert_eq!(prompt.id, "hub");
    assert!(prompt.is_default);
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert_eq!(recorded.1, "/v1/prompts/space:build+ops:prod");

    let _ = client
        .put_prompt(
            "hub",
            &protocol::PutPromptRequest {
                text: "# Hub\n".into(),
            },
        )
        .await
        .unwrap();
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "PUT");
    assert_eq!(recorded.1, "/v1/prompts/hub");
    let body: Value = serde_json::from_str(recorded.2.as_deref().unwrap()).unwrap();
    assert_eq!(body["text"], "# Hub\n");

    let removed = client
        .delete_prompt("worker:0000000000000000")
        .await
        .unwrap();
    assert_eq!(removed.id, "hub");
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "DELETE");
    assert_eq!(recorded.1, "/v1/prompts/worker:0000000000000000");

    // A named key uses the same routes with the key as the path segment.
    let _ = client.get_prompt("review").await.unwrap();
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert_eq!(recorded.1, "/v1/prompts/review");
    let _ = client
        .put_prompt(
            "review",
            &protocol::PutPromptRequest {
                text: "# Review\n".into(),
            },
        )
        .await
        .unwrap();
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "PUT");
    assert_eq!(recorded.1, "/v1/prompts/review");
    let body: Value = serde_json::from_str(recorded.2.as_deref().unwrap()).unwrap();
    assert_eq!(body["text"], "# Review\n");
    let _ = client.delete_prompt("review").await.unwrap();
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "DELETE");
    assert_eq!(recorded.1, "/v1/prompts/review");
}

#[tokio::test]
async fn document_revision_reads_use_canonical_routes_and_validate_ids() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/documents/:id/revisions",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    if uri.path().contains("space:empty:memory") {
                        return Json(json!({ "revisions": [] })).into_response();
                    }
                    if uri.query() == Some("revision=2") {
                        return Json(json!({ "revisions": [{
                            "revision": 2,
                            "markdown": "# Board v2\n",
                            "updatedBy": { "kind": "admin" },
                            "savedAtMs": 20
                        }] }))
                        .into_response();
                    }
                    Json(json!({ "revisions": [
                        {
                            "revision": 2,
                            "markdown": "# Board v2\n",
                            "updatedBy": { "kind": "admin" },
                            "savedAtMs": 20
                        },
                        {
                            "revision": 1,
                            "markdown": "# Board v1\n",
                            "updatedBy": { "kind": "worker", "workerId": "0000000000000000" },
                            "savedAtMs": 10
                        }
                    ] }))
                    .into_response()
                },
            ),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let list = client
        .list_document_revisions("space:myrlet:board")
        .await
        .unwrap();
    assert_eq!(list.revisions.len(), 2);
    assert_eq!(list.revisions[0].revision, 2);
    assert_eq!(list.revisions[1].markdown, "# Board v1\n");
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.0, "GET");
    assert_eq!(recorded.1, "/v1/documents/space:myrlet:board/revisions");

    let revision = client.get_document_revision("hub:memory", 2).await.unwrap();
    assert_eq!(revision.revision, 2);
    assert_eq!(revision.markdown, "# Board v2\n");
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(recorded.1, "/v1/documents/hub:memory/revisions?revision=2");

    let missing = client
        .get_document_revision("space:empty:memory", 1)
        .await
        .unwrap_err();
    assert!(matches!(missing, ClientError::Decode(_)), "{missing:?}");
    let recorded = seen.0.lock().unwrap().pop().unwrap();
    assert_eq!(
        recorded.1,
        "/v1/documents/space:empty:memory/revisions?revision=1"
    );

    let invalid = client.list_document_revisions("doc:hub").await.unwrap_err();
    assert!(
        matches!(invalid, ClientError::InvalidArgument(_)),
        "{invalid:?}"
    );
    assert_eq!(
        seen.0.lock().unwrap().len(),
        0,
        "invalid IDs never reach the Hub"
    );
}
