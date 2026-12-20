//! Read-only full-text search route: DTO shape, query validation, Space visibility, and
//! Coordinator Document tier isolation.

use crate::common::*;

async fn seed_searchable_content(hub: &Hub) {
    let task = hub
        .post_admin(
            "/v1/tasks",
            Some("search-task"),
            Some(&json!({ "title": "Nebula task title", "prompt": "p" }).to_string()),
        )
        .await;
    assert_eq!(task.0, 201, "{}", task.1);

    let message = hub
        .post_admin(
            "/v1/spaces/general/messages",
            Some("search-message"),
            Some(&json!({ "markdown": "Nebula chat message" }).to_string()),
        )
        .await;
    assert_eq!(message.0, 201, "{}", message.1);

    let document = hub
        .request(
            "PUT",
            "/v1/documents/hub:memory",
            Some(ADMIN),
            None,
            Some(&json!({ "markdown": "Nebula hub document", "expectedRevision": 0 }).to_string()),
        )
        .await;
    assert_eq!(document.0, 200, "{}", document.1);
}

#[tokio::test]
async fn search_returns_highlighted_results_and_respects_document_tier() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection) = hub.enrolled().await;
    seed_searchable_content(&hub).await;

    let (status, body) = hub.get_admin("/v1/search?q=nebula").await;
    assert_eq!(status, 200, "{body}");
    let results = body["results"].as_array().expect("results array");
    assert_eq!(results.len(), 3);
    let kinds = results
        .iter()
        .map(|result| result["kind"].as_str().unwrap())
        .collect::<Vec<_>>();
    assert!(kinds.contains(&"task"));
    assert!(kinds.contains(&"message"));
    assert!(kinds.contains(&"doc"));
    for result in results {
        assert!(result["id"].is_string(), "{result}");
        assert!(
            result["snippet"].as_str().unwrap().contains("<mark>"),
            "snippet must highlight matches: {result}"
        );
        assert!(result["timestampMs"].is_i64(), "{result}");
        assert!(result.get("spaceId").is_some(), "{result}");
    }
    let doc = results
        .iter()
        .find(|result| result["kind"] == "doc")
        .unwrap();
    assert_eq!(doc["id"], "hub:memory");
    assert!(doc["spaceId"].is_null(), "{doc}");

    // An ordinary Worker sees readable Tasks and Space Chat messages, never Documents.
    let (status, body) = hub
        .request("GET", "/v1/search?q=nebula", Some(&credential), None, None)
        .await;
    assert_eq!(status, 200, "{body}");
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "{body}");
    assert!(results.iter().all(|result| result["kind"] != "doc"));

    let (status, body) = hub
        .request(
            "GET",
            "/v1/search?q=nebula&kind=doc",
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(status, 403, "{body}");
    assert_eq!(body["error"], "Forbidden");
    assert_eq!(body["requiredTier"], "owner");
    assert_eq!(body["currentTier"], "worker");

    // Promoting the Worker to Owner unlocks Document results.
    hub.set_tier(&worker_id, "owner").await;
    let (status, body) = hub
        .request(
            "GET",
            "/v1/search?q=nebula&kind=doc",
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["results"].as_array().unwrap().len(), 1);

    // Kind and limit filters apply, and unauthenticated requests are rejected.
    let (status, body) = hub.get_admin("/v1/search?q=nebula&kind=task&limit=1").await;
    assert_eq!(status, 200, "{body}");
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0]["kind"], "task");

    let (status, _) = hub
        .request("GET", "/v1/search?q=nebula", None, None, None)
        .await;
    assert_eq!(status, 401);
}

#[tokio::test]
async fn search_validates_queries_and_conceals_unreadable_spaces() {
    let hub = start().await;
    let (worker_id, credential, _socket, _connection) = hub.enrolled().await;
    seed_searchable_content(&hub).await;

    let (status, body) = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(&json!({ "id": "secret", "name": "Secret" }).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let (status, body) = hub
        .post_admin(
            "/v1/tasks",
            Some("secret-task"),
            Some(
                &json!({ "title": "Nebula secret task", "prompt": "p", "spaceId": "secret" })
                    .to_string(),
            ),
        )
        .await;
    assert_eq!(status, 201, "{body}");
    let (status, body) = hub
        .post_admin(
            "/v1/spaces/secret/messages",
            Some("secret-message"),
            Some(&json!({ "markdown": "Nebula secret message" }).to_string()),
        )
        .await;
    assert_eq!(status, 201, "{body}");

    // An ordinary Worker cannot search the restricted Space, and a missing Space is 404.
    for path in [
        "/v1/search?q=nebula&spaceId=secret",
        "/v1/search?q=nebula&spaceId=missing",
    ] {
        let (status, body) = hub
            .request("GET", path, Some(&credential), None, None)
            .await;
        assert_eq!(status, 404, "{path}: {body}");
    }
    let (status, body) = hub
        .request("GET", "/v1/search?q=nebula", Some(&credential), None, None)
        .await;
    assert_eq!(status, 200, "{body}");
    assert!(
        body["results"]
            .as_array()
            .unwrap()
            .iter()
            .all(|result| result["spaceId"] != "secret"),
        "restricted Space results leak: {body}"
    );

    // Admin sees the restricted Space and can filter to it.
    let (status, body) = hub.get_admin("/v1/search?q=nebula&spaceId=secret").await;
    assert_eq!(status, 200, "{body}");
    let results = body["results"].as_array().unwrap();
    assert_eq!(results.len(), 2, "{body}");
    assert!(results.iter().all(|result| result["spaceId"] == "secret"));

    // Granting read access lets the Worker search that Space.
    let (status, body) = hub
        .request(
            "PUT",
            &format!("/v1/spaces/secret/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(&json!({ "level": "read" }).to_string()),
        )
        .await;
    assert_eq!(status, 200, "{body}");
    let (status, body) = hub
        .request(
            "GET",
            "/v1/search?q=nebula&spaceId=secret",
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["results"].as_array().unwrap().len(), 2);

    for path in [
        "/v1/search",
        "/v1/search?q=",
        "/v1/search?q=%20%20",
        "/v1/search?q=a%00b",
        "/v1/search?q=nebula&unknown=1",
        "/v1/search?q=nebula&kind=user",
        "/v1/search?q=nebula&limit=0",
        "/v1/search?q=nebula&limit=101",
        "/v1/search?q=nebula&q=nebula",
    ] {
        let (status, body) = hub.get_admin(path).await;
        assert_eq!(status, 400, "{path}: {body}");
        assert_eq!(body["error"], "InvalidInput", "{path}: {body}");
    }
    let long = format!("/v1/search?q={}", "a".repeat(257));
    let (status, body) = hub.get_admin(&long).await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["param"], "q");
}
