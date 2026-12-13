#![allow(unused_imports)]

use crate::common::{self, *};

#[tokio::test]
async fn task_tree_supports_the_documented_query_parameters() {
    let hub = start().await;
    let root = json!({ "title": "Root", "prompt": "p" }).to_string();
    let root = hub
        .post_admin("/v1/tasks", Some("tree-root"), Some(&root))
        .await;
    assert_eq!(root.0, 201, "{}", root.1);
    let root_id = root.1["task"]["id"].as_str().unwrap().to_string();
    let child = json!({ "title": "Child", "prompt": "p", "parentTaskId": root_id }).to_string();
    let child = hub
        .post_admin("/v1/tasks", Some("tree-child"), Some(&child))
        .await;
    assert_eq!(child.0, 201, "{}", child.1);
    let child_id = child.1["task"]["id"].as_str().unwrap().to_string();

    // A global full read never populates `related`: global readers already enumerate Tasks.
    let (status, body) = hub.get_admin(&format!("/v1/tasks/{root_id}")).await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["related"], json!([]));
    assert_eq!(body["relatedTruncated"], false);

    // The Web, CLI, and client all send direction/maxDepth/limit; exercise the cap.
    let (status, body) = hub
        .get_admin(&format!(
            "/v1/tasks/{root_id}/tree?direction=descendants&maxDepth=1&limit=1"
        ))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["rootTaskId"], root_id);
    assert_eq!(body["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(body["tasks"][0]["id"], root_id);
    assert_eq!(body["truncated"], true);

    let (status, body) = hub
        .get_admin(&format!(
            "/v1/tasks/{child_id}/tree?direction=ancestors&maxDepth=1&limit=10"
        ))
        .await;
    assert_eq!(status, 200, "{body}");
    assert_eq!(body["tasks"].as_array().unwrap().len(), 2);
    let bad = hub
        .get_admin(&format!("/v1/tasks/{root_id}/tree?direction=sideways"))
        .await;
    assert_eq!(bad.0, 400, "{}", bad.1);
    let bad = hub
        .get_admin(&format!("/v1/tasks/{root_id}/tree?maxDept=1"))
        .await;
    assert_eq!(bad.0, 400, "{}", bad.1);
}

#[tokio::test]
async fn snapshot_and_task_list_stay_bounded_and_camel_case() {
    let hub = start().await;
    let definition = json!({ "title": "t", "prompt": "p" }).to_string();
    let created = hub
        .post_admin("/v1/tasks", Some("list-1"), Some(&definition))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);

    // Fill past the Snapshot bound directly through the store so the cap itself is asserted
    // rather than only the response shape for one Task.
    let task_definition: protocol::TaskDefinition = serde_json::from_str(&definition).unwrap();
    for index in 0..500 {
        hub.store()
            .create_task(
                format!("cap-{index}"),
                task_definition.clone(),
                store::access::Coordinator::Admin,
                1_764_070_000_000,
            )
            .await
            .unwrap();
    }

    let snapshot = hub.get_admin("/v1/snapshot").await;
    assert_eq!(snapshot.1["schemaVersion"], SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(
        snapshot.1["tasks"].as_array().unwrap().len(),
        500,
        "the Snapshot is bounded to 500 Tasks"
    );
    assert_eq!(snapshot.1["tasksTruncated"], true);
    assert_eq!(snapshot.1["totalTasks"], 501);
    assert!(snapshot.1["tasks"][0]["blockedBy"].is_array());
    let listed = hub.get_admin("/v1/tasks?limit=1").await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    assert_eq!(listed.1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(listed.1["totalTasks"], 501);
    assert_eq!(listed.1["truncated"], true);
}

#[tokio::test]
async fn task_list_filters_paginates_and_validates_input() {
    let hub = start().await;
    for id in ["build", "deploy"] {
        let body = json!({ "id": id, "name": id }).to_string();
        assert_eq!(hub.post_admin("/v1/spaces", None, Some(&body)).await.0, 201);
    }
    for (key, space_id) in [("a", "build"), ("b", "build"), ("c", "deploy")] {
        let body = json!({ "title": key, "prompt": "p", "spaceId": space_id }).to_string();
        assert_eq!(
            hub.post_admin("/v1/tasks", Some(key), Some(&body)).await.0,
            201
        );
    }

    // A Space filter narrows the page and reports the filtered total.
    let filtered = hub.get_admin("/v1/tasks?spaceId=build").await;
    assert_eq!(filtered.0, 200, "{}", filtered.1);
    assert_eq!(filtered.1["totalTasks"], 2);
    assert!(filtered.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|task| task["spaceId"] == "build"));

    // Paging with `limit` yields a `nextCursor` that continues without repeating a Task,
    // and `totalTasks` stays the full match count on every page.
    let first = hub.get_admin("/v1/tasks?limit=1").await;
    assert_eq!(first.1["tasks"].as_array().unwrap().len(), 1);
    assert_eq!(first.1["truncated"], true);
    assert_eq!(first.1["totalTasks"], 3);
    let cursor = first.1["nextCursor"].as_str().expect("nextCursor");
    let second = hub
        .get_admin(&format!("/v1/tasks?limit=10&cursor={}", url_escape(cursor)))
        .await;
    assert_eq!(second.0, 200, "{}", second.1);
    assert_eq!(
        second.1["totalTasks"], 3,
        "totalTasks is the filtered count, not the remainder after the cursor"
    );
    let seen: Vec<&str> = first.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .chain(second.1["tasks"].as_array().unwrap())
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    let unique: std::collections::HashSet<&str> = seen.iter().copied().collect();
    assert_eq!(seen.len(), unique.len(), "pages never repeat a Task");
    assert_eq!(second.1["nextCursor"], serde_json::Value::Null);
    assert_eq!(second.1["truncated"], false);

    // An unknown status and a malformed cursor are bad requests, not empty pages.
    assert_eq!(hub.get_admin("/v1/tasks?status=bogus").await.0, 400);
    assert_eq!(hub.get_admin("/v1/tasks?cursor=nope").await.0, 400);
    assert_eq!(hub.get_admin("/v1/tasks?statu=queued").await.0, 400);
    assert_eq!(hub.get_admin("/v1/events?cursor=1").await.0, 400);
}

#[tokio::test]
async fn task_list_archive_filter_selects_rows_and_agrees_with_total_tasks() {
    let hub = start().await;
    let (worker_id, _credential) = hub.pair().await;
    let worker = WorkerId::new(&worker_id);
    let inventory: protocol::WorkerInventory = serde_json::from_value(json!({
        "slots": 1,
        "capabilities": [],
        "executors": [{ "kind": "claude", "models": [] }],
    }))
    .unwrap();
    hub.store()
        .record_inventory(worker.clone(), inventory, 1)
        .await
        .unwrap();
    hub.store().approve_worker(worker.clone(), 1).await.unwrap();

    let active_body = json!({ "title": "active", "prompt": "p" }).to_string();
    let active = hub
        .post_admin("/v1/tasks", Some("active"), Some(&active_body))
        .await;
    assert_eq!(active.0, 201, "{}", active.1);
    let active_id = active.1["task"]["id"].as_str().unwrap().to_string();
    let terminal_body = json!({ "title": "terminal", "prompt": "p" }).to_string();
    let terminal = hub
        .post_admin("/v1/tasks", Some("terminal"), Some(&terminal_body))
        .await;
    assert_eq!(terminal.0, 201, "{}", terminal.1);
    let terminal_id = terminal.1["task"]["id"].as_str().unwrap().to_string();

    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let claim: protocol::ClaimTaskRequest = serde_json::from_value(json!({
        "taskId": terminal_id,
        "slotId": "slot-1",
    }))
    .unwrap();
    hub.store()
        .claim_task(worker.clone(), claim, now_ms)
        .await
        .unwrap();
    // A definite no-launch: a `Rejected` (no Round) then `Finish` releases the claim, so the
    // Task becomes terminal and eligible for archival.
    hub.store()
        .report_lifecycle(
            worker.clone(),
            protocol::TaskId::new(&terminal_id),
            protocol::LifecycleReport {
                seq: 1,
                observed_at_ms: now_ms,
                event: protocol::LifecycleEvent::Rejected { request_id: None },
            },
            now_ms,
        )
        .await
        .unwrap();
    hub.store()
        .report_lifecycle(
            worker,
            protocol::TaskId::new(&terminal_id),
            protocol::LifecycleReport {
                seq: 2,
                observed_at_ms: now_ms,
                event: protocol::LifecycleEvent::Finish,
            },
            now_ms,
        )
        .await
        .unwrap();
    let archived_at_ms = now_ms + protocol::TASK_ARCHIVE_AFTER_TERMINAL_MS;
    let sweep = hub
        .store()
        .prune_retained(
            0,
            0,
            std::path::PathBuf::from("/nonexistent-myrlet-artifacts"),
            0,
            archived_at_ms,
        )
        .await
        .unwrap();
    assert_eq!(sweep.archived_tasks, 1);

    let only = hub.get_admin("/v1/tasks?archived=only").await;
    assert_eq!(only.0, 200, "{}", only.1);
    assert_eq!(only.1["totalTasks"], 1);
    assert_eq!(only.1["tasks"][0]["id"], terminal_id);
    assert_eq!(only.1["tasks"][0]["archivedAtMs"], json!(archived_at_ms));

    let exclude = hub.get_admin("/v1/tasks?archived=exclude").await;
    assert_eq!(exclude.0, 200, "{}", exclude.1);
    assert_eq!(exclude.1["totalTasks"], 1);
    assert_eq!(exclude.1["tasks"][0]["id"], active_id);
    assert!(exclude.1["tasks"][0]["archivedAtMs"].is_null());

    let include = hub.get_admin("/v1/tasks?archived=include").await;
    assert_eq!(include.0, 200, "{}", include.1);
    assert_eq!(include.1["totalTasks"], 2);

    for path in [
        "/v1/tasks?archived=bogus",
        "/v1/tasks?archived=only&archived=include",
    ] {
        let bad = hub.get_admin(path).await;
        assert_eq!(bad.0, 400, "{path}: {}", bad.1);
        assert_eq!(bad.1["error"], "InvalidInput", "{path}: {}", bad.1);
        assert_eq!(bad.1["param"], "archived", "{path}: {}", bad.1);
    }
}

/// Percent-encode a cursor for use in a query string.
fn url_escape(raw: &str) -> String {
    raw.bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

#[tokio::test]
async fn a_worker_reads_only_the_task_it_claimed_and_one_hop_relatives() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;

    // One root groups three siblings: the claimed Task, its dependency, and a stranger.
    // An unrelated root stays completely outside the tree.
    let root = queued_task(&hub, "root", "Root").await;
    let sibling = |title: &str, dependencies: &[&str]| {
        json!({
            "title": title,
            "prompt": "p",
            "parentTaskId": root,
            "dependencies": dependencies,
        })
        .to_string()
    };
    let dependency = {
        let created = hub
            .post_admin(
                "/v1/tasks",
                Some("dependency"),
                Some(&sibling("Dependency", &[])),
            )
            .await;
        created.1["task"]["id"].as_str().unwrap().to_owned()
    };
    let assigned = {
        let body = sibling("Assigned", &[&dependency]);
        let created = hub
            .post_admin("/v1/tasks", Some("assigned"), Some(&body))
            .await;
        created.1["task"]["id"].as_str().unwrap().to_owned()
    };
    let stranger = {
        let created = hub
            .post_admin(
                "/v1/tasks",
                Some("stranger"),
                Some(&sibling("Stranger", &[])),
            )
            .await;
        created.1["task"]["id"].as_str().unwrap().to_owned()
    };
    let unrelated = queued_task(&hub, "unrelated", "Unrelated").await;

    // Before any claim the Worker holds nothing, so every Task is invisible.
    for candidate in [&assigned, &dependency, &stranger, &root, &unrelated] {
        let hidden = hub
            .request(
                "GET",
                &format!("/v1/tasks/{candidate}"),
                Some(&credential),
                None,
                None,
            )
            .await;
        assert_eq!(hidden.0, 404, "{candidate}: {}", hidden.1);
        assert_eq!(hidden.1["error"], "NotFound");
    }

    // A committed claim establishes assignment of exactly one Task.
    let (mut socket, connection) = hub.connect(&worker_id, &credential).await;
    hub.approve(&worker_id).await;
    let _ = read_frame(&mut socket).await; // the wakeup hint for a queued Task
    let claim = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&dependency),
        )
        .await;
    assert_eq!(claim.0, 200, "{}", claim.1);

    // The claimed Task reads in full and lists its one-hop relatives.
    let owned = hub
        .request(
            "GET",
            &format!("/v1/tasks/{dependency}"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(owned.0, 200, "{}", owned.1);
    assert_eq!(owned.1["task"]["id"], dependency);
    assert_eq!(owned.1["task"]["claimedWorkerId"], worker_id);
    let related_ids: Vec<&str> = owned.1["related"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    assert_eq!(related_ids.len(), 2, "{related_ids:?}");
    assert!(related_ids.iter().any(|id| id == &root));
    assert!(related_ids.iter().any(|id| id == &assigned));
    assert!(!related_ids.iter().any(|id| id == &stranger));
    assert!(!related_ids.iter().any(|id| id == &unrelated));
    assert_eq!(owned.1["relatedTruncated"], false);

    // A related summary never carries the prompt, claim, Result, or Activity.
    let related_task = owned.1["related"]
        .as_array()
        .unwrap()
        .iter()
        .find(|task| task["id"] == assigned.as_str())
        .expect("dependent summary");
    assert!(related_task["task"].is_null());
    assert!(related_task["claimedWorkerId"].is_null());
    assert!(related_task["deliverable"].is_null());
    assert!(related_task["prompt"].is_null());
    assert!(related_task.get("rounds").is_none() || related_task["rounds"].is_null());
    assert!(related_task["progressSummary"].is_null());

    // A directly related Task is a limited summary, never a full record.
    let related = hub
        .request(
            "GET",
            &format!("/v1/tasks/{assigned}"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(related.0, 200, "{}", related.1);
    assert!(related.1["task"].is_null());
    assert_eq!(related.1["summary"]["id"], assigned);
    assert!(
        related.1["summary"].get("rounds").is_none() || related.1["summary"]["rounds"].is_null()
    );
    assert!(related.1["summary"]["progressSummary"].is_null());

    // Unrelated Tasks stay concealed with a not-found response.
    for path in [
        format!("/v1/tasks/{unrelated}"),
        format!("/v1/tasks/{stranger}"),
    ] {
        let (status, body) = hub
            .request("GET", &path, Some(&credential), None, None)
            .await;
        assert_eq!(status, 404, "{path}: {body}");
        assert_eq!(body["error"], "NotFound", "{path}: {body}");
    }
    // Global listings are a tier denial, not a concealment: name the required/current tier.
    for path in ["/v1/tasks", "/v1/workers", "/v1/snapshot"] {
        let (status, body) = hub
            .request("GET", path, Some(&credential), None, None)
            .await;
        assert_eq!(status, 403, "{path}: {body}");
        assert_eq!(body["error"], "Forbidden", "{path}: {body}");
        assert_eq!(body["requiredTier"], "owner", "{path}: {body}");
        assert_eq!(body["currentTier"], "worker", "{path}: {body}");
    }
    // The direct parent is a one-hop relative, but only as a summary.
    let parent = hub
        .request(
            "GET",
            &format!("/v1/tasks/{root}"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(parent.0, 200, "{}", parent.1);
    assert!(parent.1["task"].is_null());
    assert_eq!(parent.1["summary"]["id"], root);

    // The claimed Task's tree anchors to one hop instead of expanding the subtree.
    let tree = hub
        .request(
            "GET",
            &format!("/v1/tasks/{dependency}/tree"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(tree.0, 200, "{}", tree.1);
    assert_eq!(tree.1["tasks"][0]["id"], dependency);
    for related in tree.1["related"].as_array().unwrap() {
        assert!(related["prompt"].is_null());
        assert!(related["claimedWorkerId"].is_null());
    }
    // Worker-scoped tree reads have a fixed shape; traversal bounds are rejected rather
    // than accepted and silently ignored.
    for query in ["direction=ancestors", "maxDepth=1", "limit=10"] {
        let rejected = hub
            .request(
                "GET",
                &format!("/v1/tasks/{dependency}/tree?{query}"),
                Some(&credential),
                None,
                None,
            )
            .await;
        assert_eq!(rejected.0, 400, "{query}: {}", rejected.1);
        assert_eq!(rejected.1["error"], "InvalidInput", "{query}");
        assert_eq!(rejected.1["param"], query.split('=').next().unwrap());
    }
    // An anchor outside the Worker's claim is concealed.
    let foreign_tree = hub
        .request(
            "GET",
            &format!("/v1/tasks/{unrelated}/tree"),
            Some(&credential),
            None,
            None,
        )
        .await;
    assert_eq!(foreign_tree.0, 404, "{}", foreign_tree.1);
}
