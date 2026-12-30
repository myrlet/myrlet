use super::*;
use client::HubAdmin;

fn task_record() -> Value {
    json!({
        "id": "ABCDEFGHJKMNPQRS",
        "rootTaskId": "ABCDEFGHJKMNPQRS",
        "depth": 1,
        "status": "held",
        "ownerWorkerId": null,
        "createdAtMs": 10,
        "updatedAtMs": 10,
        "finishedAtMs": null,
        "task": { "title": "Verify the build", "prompt": "Run the test suite." },
        "blockedBy": [],
        "claimedWorkerId": null,
        "slotId": null,
        "executorKind": null,
        "claimedAtMs": null,
        "cancelState": null,
        "cancelReason": null,
        "deliverable": { "result": null, "artifacts": [], "links": [] },
        "rounds": { "current": null, "observed": 0, "settled": 0,
                    "completedSteps": 0, "knownSteps": 0, "activeMs": 0, "usage": null },
        "workerOnline": false,
        "controlAvailable": false,
        "activityCount": 0,
        "run": null,
        "subtree": { "total": 1, "draft": 0, "held": 1, "queued": 0, "starting": 0, "running": 0,
                     "idle": 0, "closing": 0, "finished": 0, "failed":0, "cancelled": 0 }
    })
}

#[test]
fn invalid_base_urls_are_rejected() {
    assert!(matches!(
        Client::new("not-a-url", "token"),
        Err(ClientError::InvalidUrl(_))
    ));
    assert!(matches!(
        Client::new("ftp://hub.example", "token"),
        Err(ClientError::InvalidUrl(_))
    ));
}

#[tokio::test]
async fn admin_credential_revocation_rejects_dot_path_segments_without_requests() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .fallback(
            |State(seen): State<SeenPaths>, request: axum::extract::Request| async move {
                seen.0.lock().unwrap().push((
                    request.method().to_string(),
                    request.uri().to_string(),
                    None,
                ));
                StatusCode::NO_CONTENT
            },
        )
        .with_state(seen.clone());
    let admin = HubAdmin::new(&spawn(app).await, "admin-token", None).unwrap();

    for credential_id in [".", ".."] {
        let error = admin
            .revoke_credential(credential_id)
            .await
            .expect_err("dot path segments must be rejected");
        assert!(
            matches!(error, ClientError::InvalidArgument(_)),
            "{credential_id:?} returned {error:?}"
        );
    }
    assert!(seen.0.lock().unwrap().is_empty());
}

/// Rejection is shared by every ID route: the value must be one protocol path segment,
/// so dot segments, the percent-encoded dot segments a URL parser would collapse,
/// separators, query/fragment delimiters, non-ASCII, and over-long values never reach a
/// request. The error message states the rule without echoing the rejected value.
#[tokio::test]
async fn path_segments_that_could_escape_the_route_are_rejected_client_side() {
    let client = Client::new("http://127.0.0.1:1", "token").unwrap();
    let mut bad = [
        "",
        ".",
        "..",
        "%2e",
        "%2e%2e",
        "%2E%2E",
        ".%2e",
        "..%2fworkers",
        "tasks/../workers",
        "a/b",
        "a\\b",
        "a?x=1",
        "a#fragment",
        "a b",
        "wkr_Ünicode",
    ]
    .map(str::to_string)
    .to_vec();
    bad.push("a".repeat(129));

    for raw in bad {
        assert!(TaskId::new(raw.as_str()).is_err(), "Task ID {raw:?}");
        assert!(WorkerId::new(raw.as_str()).is_err(), "Worker ID {raw:?}");
        let rejected = || {
            Err(ClientError::InvalidArgument(
                "the value is not a canonical identifier for its kind".to_string(),
            ))
        };
        assert_eq!(
            client
                .get_space(&SpaceId::new(raw.as_str()))
                .await
                .map(|_| ()),
            rejected(),
            "Space ID {raw:?}"
        );
        assert_eq!(
            client.remove_capability(raw.as_str()).await.map(|_| ()),
            rejected(),
            "capability name {raw:?}"
        );
    }
}

/// Valid IDs and capability names still reach the Hub unchanged, including Space IDs
/// with the `+` and `:` characters their own identifier rule allows.
#[tokio::test]
async fn valid_ids_and_capability_names_still_reach_the_hub() {
    let seen = SeenPaths::default();
    let app = Router::new()
        .route(
            "/v1/tasks/:id",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({ "task": task_record() }))
                },
            ),
        )
        .route(
            "/v1/workers/:id",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({ "worker": {
                        "workerId": "0000000000000000",
                        "online": true,
                        "revoked": false,
                        "approval": "approved",
                        "permissionTier": "owner",
                        "draining": false,
                        "lastSeenAtMs": 1,
                        "activeTasks": 0,
                        "inventory": null,
                        "name": null
                    }}))
                },
            ),
        )
        .route(
            "/v1/spaces/:id",
            get(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("GET".to_string(), uri.to_string(), None));
                    Json(json!({
                        "id": "build+ops:prod",
                        "name": "Build ops",
                        "createdAtMs": 1,
                        "updatedAtMs": 2
                    }))
                },
            ),
        )
        .route(
            "/v1/capabilities/:name",
            axum::routing::delete(
                |State(seen): State<SeenPaths>, uri: axum::http::Uri| async move {
                    seen.0
                        .lock()
                        .unwrap()
                        .push(("DELETE".to_string(), uri.to_string(), None));
                    Json(json!({ "name": "docker-build", "removed": true }))
                },
            ),
        )
        .with_state(seen.clone());
    let client = admin_client(app).await;

    let read = client
        .get_task(&TaskId::new("ABCDEFGHJKMNPQRT").unwrap())
        .await
        .unwrap();
    let protocol::TaskReadResponse::Full { task, .. } = read;
    assert_eq!(task.id, TaskId::new("ABCDEFGHJKMNPQRS").unwrap());
    let worker = client
        .get_worker(&WorkerId::new("0000000000000000").unwrap())
        .await
        .unwrap();
    assert_eq!(
        worker.worker.worker_id,
        WorkerId::new("0000000000000000").unwrap()
    );
    let space = client
        .get_space(&SpaceId::new("build+ops:prod"))
        .await
        .unwrap();
    assert_eq!(space.id, SpaceId::new("build+ops:prod"));
    let removed = client.remove_capability("docker-build").await.unwrap();
    assert!(removed.removed);

    let paths: Vec<(String, String)> = seen
        .0
        .lock()
        .unwrap()
        .iter()
        .map(|request| (request.0.clone(), request.1.clone()))
        .collect();
    assert_eq!(
        paths,
        vec![
            ("GET".to_string(), "/v1/tasks/ABCDEFGHJKMNPQRT".to_string()),
            (
                "GET".to_string(),
                "/v1/workers/0000000000000000".to_string()
            ),
            ("GET".to_string(), "/v1/spaces/build+ops:prod".to_string()),
            (
                "DELETE".to_string(),
                "/v1/capabilities/docker-build".to_string()
            ),
        ]
    );
}

#[test]
fn origin_rejections_do_not_echo_embedded_credentials() {
    for raw in [
        "https://private-marker@hub.example",
        "ftp://hub.example/private-marker",
        "not-a-url/private-marker",
    ] {
        let client_error = match Client::new(raw, "private-marker") {
            Ok(_) => panic!("an invalid client origin must be rejected"),
            Err(error) => error,
        };
        assert!(matches!(client_error, ClientError::InvalidUrl(_)), "{raw}");
        assert!(!format!("{client_error:?} {client_error}").contains("private-marker"));

        let admin_error = match HubAdmin::new(raw, "private-marker", None) {
            Ok(_) => panic!("an invalid Admin origin must be rejected"),
            Err(error) => error,
        };
        assert!(matches!(admin_error, ClientError::InvalidUrl(_)), "{raw}");
        assert!(!format!("{admin_error:?} {admin_error}").contains("private-marker"));
    }
}
