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
async fn task_tree_walks_five_levels_clips_bounds_and_filters_children() {
    let hub = start().await;
    let level1 = create_child(&hub, "l1", None).await;
    let level2a = create_child(&hub, "l2a", Some(&level1)).await;
    let level2b = create_child(&hub, "l2b", Some(&level1)).await;
    let level3 = create_child(&hub, "l3", Some(&level2a)).await;
    let level4 = create_child(&hub, "l4", Some(&level3)).await;
    let level5 = create_child(&hub, "l5", Some(&level4)).await;
    let other_root = create_child(&hub, "other-root", None).await;
    let other_child = create_child(&hub, "other-child", Some(&other_root)).await;

    // A sixth level is refused outright.
    let too_deep = hub
        .post_admin(
            "/v1/tasks",
            Some("l6"),
            Some(
                &json!({
                    "title": "l6",
                    "prompt": "p",
                    "parentTaskId": level5,
                })
                .to_string(),
            ),
        )
        .await;
    assert_eq!(too_deep.0, 400, "{}", too_deep.1);
    assert_eq!(too_deep.1["error"], "InvalidInput");
    assert_eq!(too_deep.1["message"], "task tree cannot exceed 5 levels");

    // The default tree is every descendant, level by level, with no unrelated roots.
    let descendants = hub.get_admin(&format!("/v1/tasks/{level1}/tree")).await;
    assert_eq!(descendants.0, 200, "{}", descendants.1);
    assert_eq!(descendants.1["rootTaskId"], level1);
    assert_eq!(descendants.1["truncated"], false);
    let mut second_level = vec![level2a.clone(), level2b.clone()];
    second_level.sort();
    let mut expected = vec![level1.clone()];
    expected.extend(second_level.iter().cloned());
    expected.extend([level3.clone(), level4.clone(), level5.clone()]);
    assert_eq!(response_task_ids(&descendants.1), expected);
    assert!(response_task_ids(&descendants.1)
        .iter()
        .all(|id| id != &other_root && id != &other_child));

    // Ancestors run anchor-first to the root, bounded by maxDepth.
    let ancestors = hub
        .get_admin(&format!(
            "/v1/tasks/{level5}/tree?direction=ancestors&maxDepth=5"
        ))
        .await;
    assert_eq!(ancestors.0, 200, "{}", ancestors.1);
    assert_eq!(ancestors.1["rootTaskId"], level1);
    assert_eq!(ancestors.1["truncated"], false);
    assert_eq!(
        response_task_ids(&ancestors.1),
        vec![
            level5.clone(),
            level4.clone(),
            level3.clone(),
            level2a.clone(),
            level1.clone()
        ]
    );
    let clipped_ancestors = hub
        .get_admin(&format!(
            "/v1/tasks/{level5}/tree?direction=ancestors&maxDepth=2"
        ))
        .await;
    assert_eq!(clipped_ancestors.1["truncated"], true);
    assert_eq!(
        response_task_ids(&clipped_ancestors.1),
        vec![level5.clone(), level4.clone(), level3.clone()]
    );

    let clipped_descendants = hub
        .get_admin(&format!(
            "/v1/tasks/{level2a}/tree?direction=descendants&maxDepth=2"
        ))
        .await;
    assert_eq!(clipped_descendants.1["truncated"], true);
    assert_eq!(
        response_task_ids(&clipped_descendants.1),
        vec![level2a.clone(), level3.clone(), level4.clone()]
    );

    let limited = hub
        .get_admin(&format!("/v1/tasks/{level1}/tree?limit=2"))
        .await;
    assert_eq!(limited.1["truncated"], true);
    let limited_ids = response_task_ids(&limited.1);
    assert_eq!(limited_ids.len(), 2);
    assert_eq!(limited_ids[0], level1);
    assert!(limited_ids[1] == level2a || limited_ids[1] == level2b);

    let leaf = hub.get_admin(&format!("/v1/tasks/{level5}/tree")).await;
    assert_eq!(leaf.1["truncated"], false);
    assert_eq!(response_task_ids(&leaf.1), vec![level5.clone()]);
    assert_eq!(leaf.1["rootTaskId"], level1);

    // The direct-parent list filter returns only immediate children of the anchor.
    let children = hub
        .get_admin(&format!("/v1/tasks?parentTaskId={level1}&limit=200"))
        .await;
    assert_eq!(children.0, 200, "{}", children.1);
    assert_eq!(children.1["totalTasks"], 2);
    let mut child_ids = response_task_ids(&children.1);
    child_ids.sort();
    assert_eq!(child_ids, second_level);
    assert!(children.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|task| task["parentTaskId"] == level1));
    let grandchildren = hub
        .get_admin(&format!("/v1/tasks?parentTaskId={level2a}"))
        .await;
    assert_eq!(grandchildren.1["totalTasks"], 1);
    assert_eq!(grandchildren.1["tasks"][0]["id"], level3);
    let none = hub
        .get_admin(&format!("/v1/tasks?parentTaskId={level5}"))
        .await;
    assert_eq!(none.0, 200, "{}", none.1);
    assert_eq!(none.1["totalTasks"], 0);
    assert_eq!(none.1["tasks"], json!([]));
}

/// Create one root or child Task and return its id.
async fn create_child(hub: &Hub, key: &str, parent: Option<&str>) -> String {
    let mut body = json!({ "title": key, "prompt": "p" });
    if let Some(parent) = parent {
        body["parentTaskId"] = json!(parent);
    }
    let created = hub
        .post_admin("/v1/tasks", Some(key), Some(&body.to_string()))
        .await;
    assert_eq!(created.0, 201, "{key}: {}", created.1);
    created.1["task"]["id"].as_str().unwrap().to_string()
}

/// The Task IDs of one list or tree response, in response order.
fn response_task_ids(body: &Value) -> Vec<String> {
    body["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["id"].as_str().unwrap().to_string())
        .collect()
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
                store::access::Coordinator::admin(),
                1_764_070_000_000,
            )
            .await
            .unwrap();
    }

    let snapshot = hub.get_admin("/v1/snapshot").await;
    assert!(
        snapshot.1.get("schemaVersion").is_none(),
        "the Snapshot carries no schema version"
    );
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
    let worker = WorkerId::new(&worker_id).unwrap();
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
            protocol::TaskId::new(&terminal_id).unwrap(),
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
            protocol::TaskId::new(&terminal_id).unwrap(),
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
async fn a_worker_reads_authorized_spaces_and_edges_never_bypass_them() {
    let hub = start().await;
    let (worker_id, credential) = hub.pair().await;
    let (status, _) = hub
        .post_admin(
            "/v1/spaces",
            None,
            Some(r#"{"id":"private","name":"Private"}"#),
        )
        .await;
    assert_eq!(status, 201);

    // General graph: root groups the claimed Task, its dependency, and a stranger.
    let root = queued_task(&hub, "root", "Root").await;
    let sibling = |title: &str, dependencies: &[&str], space: &str| {
        let dependencies: Vec<Value> = dependencies
            .iter()
            .map(|task_id| json!({ "taskId": task_id, "condition": "finished" }))
            .collect();
        json!({
            "title": title,
            "prompt": "p",
            "parentTaskId": root,
            "spaceId": space,
            "dependencies": dependencies,
        })
        .to_string()
    };
    let dependency = {
        let created = hub
            .post_admin(
                "/v1/tasks",
                Some("dependency"),
                Some(&sibling("Dependency", &[], "general")),
            )
            .await;
        created.1["task"]["id"].as_str().unwrap().to_owned()
    };
    let assigned = {
        let body = sibling("Assigned", &[&dependency], "general");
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
                Some(&sibling("Stranger", &[], "general")),
            )
            .await;
        created.1["task"]["id"].as_str().unwrap().to_owned()
    };
    let unrelated = queued_task(&hub, "unrelated", "Unrelated").await;
    // A child of the claimed Task in a restricted Space is a direct edge relative, but the
    // edge grants no read access to that Space.
    let private_child = hub
        .post_admin(
            "/v1/tasks",
            Some("private-child"),
            Some(
                &json!({
                    "title": "Private child",
                    "prompt": "secret",
                    "parentTaskId": dependency,
                    "spaceId": "private",
                })
                .to_string(),
            ),
        )
        .await
        .1["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();

    // A pending Worker has no implicit general grant, so every Task stays concealed.
    for candidate in [
        &assigned,
        &dependency,
        &stranger,
        &root,
        &unrelated,
        &private_child,
    ] {
        let hidden = hub
            .get_as(&format!("/v1/tasks/{candidate}"), &credential)
            .await;
        assert_eq!(hidden.0, 404, "{candidate}: {}", hidden.1);
        assert_eq!(hidden.1["error"], "NotFound");
    }

    // Approval grants collaborate on general, so execute and reading follow.
    let (mut socket, connection) = hub.connect(&worker_id, &credential).await;
    hub.approve(&worker_id).await;
    let _ = read_frame(&mut socket).await; // wakeup hint for a queued Task
    let claim = hub
        .post_worker(
            "/v1/worker/claim",
            &credential,
            &connection,
            &claim_body(&dependency),
        )
        .await;
    assert_eq!(claim.0, 200, "{}", claim.1);

    // The claimed Task reads in full; its related list keeps only readable general Tasks.
    let owned = hub
        .get_as(&format!("/v1/tasks/{dependency}"), &credential)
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
    assert!(!related_ids.iter().any(|id| id == &private_child));
    assert!(!related_ids.iter().any(|id| id == &stranger));
    assert!(!related_ids.iter().any(|id| id == &unrelated));
    assert_eq!(owned.1["relatedTruncated"], false);

    // A related summary stays a limited projection: no prompt, claim, Result, or Activity.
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

    // Space read yields the full record, including Rounds and the Result body.
    for readable in [&assigned, &root, &unrelated, &stranger] {
        let full = hub
            .get_as(&format!("/v1/tasks/{readable}"), &credential)
            .await;
        assert_eq!(full.0, 200, "{readable}: {}", full.1);
        assert_eq!(full.1["task"]["id"], *readable);
        assert!(full.1["summary"].is_null());
    }

    // The restricted Task is concealed even though a parent/child edge connects it, and
    // every Task-read facade returns the same 404 body as a missing Task.
    let missing_task = "0000000000000000";
    for suffix in [
        "",
        "/tree",
        "/activity",
        "/rounds",
        "/rounds/1",
        "/eligibility",
    ] {
        let hidden = hub
            .get_as(&format!("/v1/tasks/{private_child}{suffix}"), &credential)
            .await;
        let missing = hub
            .get_as(&format!("/v1/tasks/{missing_task}{suffix}"), &credential)
            .await;
        assert_eq!(hidden.0, 404, "{suffix}: {}", hidden.1);
        assert_eq!(hidden.1["error"], "NotFound", "{suffix}: {}", hidden.1);
        assert_eq!(hidden.1, missing.1, "concealment differs for {suffix}");
    }

    // Worker Task discovery returns only readable Spaces; fleet reads stay Owner/Admin.
    let listed = hub.get_as("/v1/tasks", &credential).await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    let listed_ids: Vec<&str> = listed.1["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["id"].as_str().unwrap())
        .collect();
    assert!(listed_ids.contains(&dependency.as_str()));
    assert!(!listed_ids.contains(&private_child.as_str()));
    assert_eq!(listed.1["totalTasks"], 5);
    let spaces = hub.get_as("/v1/spaces", &credential).await;
    assert_eq!(spaces.0, 200, "{}", spaces.1);
    assert_eq!(spaces.1["spaces"].as_array().unwrap().len(), 1);
    assert_eq!(spaces.1["spaces"][0]["id"], "general");
    for path in ["/v1/workers", "/v1/snapshot", "/v1/stats"] {
        let (status, body) = hub.get_as(path, &credential).await;
        assert_eq!(status, 403, "{path}: {body}");
        assert_eq!(body["error"], "Forbidden", "{path}: {body}");
        assert_eq!(body["requiredTier"], "owner", "{path}: {body}");
        assert_eq!(body["currentTier"], "worker", "{path}: {body}");
    }

    // Explicit read grants open the restricted Space and its Task.
    let grant = hub
        .request(
            "PUT",
            &format!("/v1/spaces/private/grants/{worker_id}"),
            Some(ADMIN),
            None,
            Some(r#"{"level":"read"}"#),
        )
        .await;
    assert_eq!(grant.0, 200, "{}", grant.1);
    assert_eq!(grant.1["level"], "read");
    let opened = hub
        .get_as(&format!("/v1/tasks/{private_child}"), &credential)
        .await;
    assert_eq!(opened.0, 200, "{}", opened.1);
    assert_eq!(opened.1["task"]["id"], private_child);
    let spaces = hub.get_as("/v1/spaces", &credential).await;
    assert_eq!(spaces.1["spaces"].as_array().unwrap().len(), 2);

    // The readable Task's tree anchors to it with fixed bounds and filtered summaries.
    let tree = hub
        .get_as(&format!("/v1/tasks/{dependency}/tree"), &credential)
        .await;
    assert_eq!(tree.0, 200, "{}", tree.1);
    assert_eq!(tree.1["tasks"][0]["id"], dependency);
    for related in tree.1["related"].as_array().unwrap() {
        assert!(related["prompt"].is_null());
        assert!(related["claimedWorkerId"].is_null());
    }
    for query in ["direction=ancestors", "maxDepth=1", "limit=10"] {
        let rejected = hub
            .get_as(&format!("/v1/tasks/{dependency}/tree?{query}"), &credential)
            .await;
        assert_eq!(rejected.0, 400, "{query}: {}", rejected.1);
        assert_eq!(rejected.1["error"], "InvalidInput", "{query}");
        assert_eq!(rejected.1["param"], query.split('=').next().unwrap());
    }

    // Revoking the read grant conceals the restricted Task again.
    let revoked = hub
        .delete_admin(&format!("/v1/spaces/private/grants/{worker_id}"))
        .await;
    assert_eq!(revoked.0, 200, "{}", revoked.1);
    let hidden_again = hub
        .get_as(&format!("/v1/tasks/{private_child}"), &credential)
        .await;
    assert_eq!(hidden_again.0, 404, "{}", hidden_again.1);
}
