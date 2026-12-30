use std::collections::HashMap;

use axum::extract::Query;

use super::*;

#[tokio::test]
async fn bounded_filters_and_metadata_projection_use_their_query_contracts() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/inbox/summary",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({"tasks": [], "nextCursor": null}))
                },
            ),
        )
        .route(
            "/v1/tasks/:id/rounds",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({"rounds": [], "nextAfter": null}))
                },
            ),
        )
        .route(
            "/v1/documents/:id",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({
                        "id": "space:ops:board",
                        "spaceId": "ops",
                        "revision": 2,
                        "updatedBy": {"kind": "admin"},
                        "updatedAtMs": 9
                    }))
                },
            ),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    client
        .list_inbox_summary_for_space(&SpaceId::new("build+ops:prod"), Some(25), Some("cursor"))
        .await
        .unwrap();
    client
        .rounds_since(
            &TaskId::new("ABCDEFGHJKMNPQRS").unwrap(),
            Some(2),
            Some(50),
            Some(1234),
        )
        .await
        .unwrap();
    let document = client
        .get_document_metadata("space:ops:board")
        .await
        .unwrap();
    assert_eq!(document.revision, 2);
    assert_eq!(document.updated_at_ms, Some(9));

    let mut paths: Vec<String> = seen
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|request| request.1.clone())
        .collect();
    assert_eq!(
        paths.remove(0),
        "/v1/inbox/summary?spaceId=build%2Bops%3Aprod&limit=25&cursor=cursor"
    );
    assert_eq!(
        paths.remove(0),
        "/v1/tasks/ABCDEFGHJKMNPQRS/rounds?after=2&limit=50&sinceMs=1234"
    );
    assert_eq!(
        paths.remove(0),
        "/v1/documents/space:ops:board?metadataOnly=true"
    );
}

fn chat_message(index: usize) -> Value {
    json!({
        "id": format!("msg_{:032x}", 1000 + index),
        "spaceId": "general",
        "senderKind": "task",
        "senderWorkerId": "0000000000000000",
        "taskId": "ABCDEFGHJKMNPQRS",
        "markdown": "@owner bounded mention",
        "createdAtMs": 1000 - index as i64,
        "mentions": ["owner"],
        "deliveries": [],
        "inInbox": false,
        "visibility": "space"
    })
}

async fn messages_page(Query(query): Query<HashMap<String, String>>) -> Json<Value> {
    let messages: Vec<Value> = (0..25).map(chat_message).collect();
    let start = query
        .get("before")
        .and_then(|cursor| cursor.split_once(':'))
        .and_then(|(_, id)| {
            messages
                .iter()
                .position(|message| message["id"].as_str() == Some(id))
        })
        .map_or(0, |index| index + 1);
    let end = (start + 2).min(messages.len());
    let page = messages[start..end].to_vec();
    let next_cursor = (end < messages.len()).then(|| {
        let last = page.last().unwrap();
        format!(
            "{}:{}",
            last["createdAtMs"].as_i64().unwrap(),
            last["id"].as_str().unwrap()
        )
    });
    Json(json!({"messages": page, "nextCursor": next_cursor}))
}

#[tokio::test]
async fn owner_brief_scans_mentions_in_fixed_batches_and_omits_document_bodies() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route("/v1/snapshot", get(|| async { Json(snapshot()) }))
        .route(
            "/v1/spaces",
            get(|| async {
                Json(json!({"spaces": [{
                    "id": "general",
                    "name": "General",
                    "createdAtMs": 1,
                    "updatedAtMs": 1
                }]}))
            }),
        )
        .route(
            "/v1/inbox",
            get(|| async { Json(json!({"messages": [], "nextCursor": null})) }),
        )
        .route("/v1/spaces/:id/messages", get(messages_page))
        .route(
            "/v1/documents/:id",
            get(
                |State(seen): State<SeenPaths>,
                 axum::extract::Path(id): axum::extract::Path<String>,
                 uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({
                        "id": id,
                        "spaceId": "general",
                        "revision": 1,
                        "updatedBy": {"kind": "admin"},
                        "updatedAtMs": 2
                    }))
                },
            ),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let first = client.owner_brief(None).await.unwrap();
    assert_eq!(first.recent_owner_mentions.len(), 20);
    assert!(first.recent_owner_mentions_truncated);
    let cursor = first
        .recent_owner_mentions_next_cursor
        .as_deref()
        .expect("mention continuation cursor");
    let second = client
        .owner_brief_with_cursors(None, Some(cursor))
        .await
        .unwrap();
    assert_eq!(second.recent_owner_mentions.len(), 5);
    assert!(!second.recent_owner_mentions_truncated);
    assert!(second.recent_owner_mentions_next_cursor.is_none());

    let document_requests: Vec<String> = seen
        .0
        .lock()
        .unwrap()
        .iter()
        .filter(|request| request.1.starts_with("/v1/documents/"))
        .map(|request| request.1.clone())
        .collect();
    assert_eq!(document_requests.len(), 4);
    assert!(
        document_requests
            .iter()
            .all(|path| path.ends_with("?metadataOnly=true")),
        "{document_requests:?}"
    );
}
