//! Draft creation, visibility, counts, and the explicit manual trigger over HTTP.

use crate::common::*;

#[tokio::test]
async fn a_title_only_draft_is_visible_but_never_claimable() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft-1"),
            // Title-only capture: `prompt` is omitted entirely until the draft is edited.
            Some(&json!({ "title": "Center the empty canvas" }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    assert_eq!(created.1["status"], "draft");
    assert!(created.1.get("task").is_none());
    let task_id = created.1["id"].as_str().unwrap().to_string();

    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.0, 200, "{}", shown.1);
    assert_eq!(shown.1["task"]["task"]["prompt"], "");
    assert_eq!(shown.1["task"]["status"], "draft");

    // An explicit status filter shows it; the active/queued view does not.
    let filtered = hub.get_admin("/v1/tasks?status=draft").await;
    assert_eq!(filtered.0, 200, "{}", filtered.1);
    assert_eq!(filtered.1["totalTasks"], 1);
    assert_eq!(filtered.1["tasks"][0]["status"], "draft");
    let queued = hub.get_admin("/v1/tasks?status=queued").await;
    assert_eq!(queued.1["totalTasks"], 0);
    let stats = hub.get_admin("/v1/stats").await;
    assert_eq!(stats.1["tasks"]["draft"], 1);
    assert_eq!(stats.1["tasks"]["queued"], 0);
    assert_eq!(stats.1["queued"]["count"], 0);

    // An approved Worker with a free Slot still cannot claim a draft, and eligibility says so.
    let (_worker_id, credential, _socket, connection) = hub.enrolled().await;
    let eligibility = hub
        .get_admin(&format!("/v1/tasks/{task_id}/eligibility"))
        .await;
    assert_eq!(eligibility.0, 200, "{}", eligibility.1);
    assert_eq!(eligibility.1["claimable"], false);
    assert!(eligibility.1["diagnostics"]["queuedForMs"].is_null());
    let claim = json!({ "taskId": task_id, "slotId": "slot-1" }).to_string();
    let refused = hub
        .post_worker("/v1/worker/claim", &credential, &connection, &claim)
        .await;
    assert_eq!(refused.0, 409, "{}", refused.1);
    let unchanged = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(unchanged.1["task"]["status"], "draft");
    assert!(unchanged.1["task"]["claimedWorkerId"].is_null());
}

#[tokio::test]
async fn an_incomplete_draft_stays_a_draft_after_a_rejected_trigger() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft"),
            Some(&json!({ "title": "Not ready", "prompt": "" }).to_string()),
        )
        .await;
    let task_id = created.1["id"].as_str().unwrap().to_string();
    let refused = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/trigger"),
            Some("release-1"),
            Some("{}"),
        )
        .await;
    assert_eq!(refused.0, 400, "{}", refused.1);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "draft");
    let listed = hub.get_admin("/v1/tasks").await;
    assert_eq!(listed.1["totalTasks"], 1);
}

#[tokio::test]
async fn an_ordinary_trigger_releases_the_same_id_and_creates_no_copy() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft"),
            Some(&json!({ "title": "Ordinary", "prompt": "do it" }).to_string()),
        )
        .await;
    let task_id = created.1["id"].as_str().unwrap().to_string();
    let released = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/trigger"),
            Some("release"),
            Some("{}"),
        )
        .await;
    assert_eq!(released.0, 200, "{}", released.1);
    assert_eq!(released.1["taskId"], task_id);
    assert_eq!(released.1["status"], "queued");
    assert!(released.1["nextDraftId"].is_null());
    let listed = hub.get_admin("/v1/tasks").await;
    assert_eq!(listed.1["totalTasks"], 1);

    // Releasing it again is a conflict, not a second Task.
    let again = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/trigger"),
            Some("release-2"),
            Some("{}"),
        )
        .await;
    assert_eq!(again.0, 409, "{}", again.1);
}

#[tokio::test]
async fn a_repeat_trigger_creates_one_successor_and_replays_its_receipt() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft"),
            Some(&json!({ "title": "Repeat", "prompt": "p", "repeat": true }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["id"].as_str().unwrap().to_string();
    assert_eq!(
        hub.get_admin(&format!("/v1/tasks/{task_id}")).await.1["task"]["task"]["repeat"],
        true
    );

    let released = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/trigger"),
            Some("release-A"),
            Some("{}"),
        )
        .await;
    assert_eq!(released.0, 200, "{}", released.1);
    let successor = released.1["nextDraftId"]
        .as_str()
        .expect("a successor")
        .to_string();
    assert_ne!(successor, task_id);

    // The successor is visible immediately as an editable draft with no runtime state.
    let shown = hub.get_admin(&format!("/v1/tasks/{successor}")).await;
    assert_eq!(shown.1["task"]["status"], "draft");
    assert_eq!(shown.1["task"]["task"]["prompt"], "p");
    assert_eq!(shown.1["task"]["task"]["repeat"], true);
    // The released draft was a root, so the successor is a new root.
    assert_eq!(shown.1["task"]["rootTaskId"], successor);
    assert_eq!(shown.1["task"]["depth"], 1);
    assert!(shown.1["task"]["claimedWorkerId"].is_null());
    assert_eq!(
        shown.1["task"]["rounds"]["current"],
        serde_json::Value::Null
    );
    assert_eq!(shown.1["task"]["rounds"]["observed"], 0);

    // A duplicate key replays the same receipt, successor included.
    let replay = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/trigger"),
            Some("release-A"),
            Some("{}"),
        )
        .await;
    assert_eq!(replay.0, 200, "{}", replay.1);
    assert_eq!(replay.1, released.1);
    // A different key cannot transition the already released draft again.
    let other = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/trigger"),
            Some("release-B"),
            Some("{}"),
        )
        .await;
    assert_eq!(other.0, 409, "{}", other.1);
    let listed = hub.get_admin("/v1/tasks").await;
    assert_eq!(listed.1["totalTasks"], 2);
}

#[tokio::test]
async fn a_worker_tier_caller_cannot_edit_or_trigger_a_draft() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft"),
            Some(&json!({ "title": "Admin draft", "prompt": "p" }).to_string()),
        )
        .await;
    let task_id = created.1["id"].as_str().unwrap().to_string();
    let (_worker_id, credential, _socket, connection) = hub.enrolled().await;

    let edited = hub
        .request_with(
            "PATCH",
            &format!("/v1/tasks/{task_id}"),
            Some(&credential),
            Some("edit"),
            Some(&json!({ "prompt": "hijack" }).to_string()),
            Some(&connection),
        )
        .await;
    assert_eq!(edited.0, 403, "{}", edited.1);
    let triggered = hub
        .request_with(
            "POST",
            &format!("/v1/tasks/{task_id}/trigger"),
            Some(&credential),
            Some("release"),
            Some("{}"),
            Some(&connection),
        )
        .await;
    assert_eq!(triggered.0, 403, "{}", triggered.1);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "draft");
    assert_eq!(shown.1["task"]["task"]["prompt"], "p");
}

#[tokio::test]
async fn direct_submit_keeps_authorizing_execution() {
    let hub = start().await;
    let submitted = hub
        .post_admin(
            "/v1/tasks",
            Some("submit"),
            Some(&json!({ "title": "Direct", "prompt": "p" }).to_string()),
        )
        .await;
    assert_eq!(submitted.0, 201, "{}", submitted.1);
    assert_eq!(submitted.1["task"]["status"], "queued");
    assert_eq!(submitted.1["eligible"], true);

    // Title-only capture is a draft behavior: ordinary submit still requires a prompt.
    let missing_prompt = hub
        .post_admin(
            "/v1/tasks",
            Some("submit-title-only"),
            Some(&json!({ "title": "Direct" }).to_string()),
        )
        .await;
    assert_eq!(missing_prompt.0, 400, "{}", missing_prompt.1);

    let stats = hub.get_admin("/v1/stats").await;
    assert_eq!(stats.1["tasks"]["draft"], 0);
}

#[tokio::test]
async fn admin_can_trigger_but_cannot_grant_a_schedule() {
    let hub = start().await;
    let body =
        json!({"title":"audit", "prompt":"report", "triggerAtMs":protocol::now_ms() + 60_000})
            .to_string();
    let (status, error) = hub
        .post_admin("/v1/tasks/drafts", Some("admin"), Some(&body))
        .await;
    assert_eq!(status, 403);
    assert!(error["message"]
        .as_str()
        .unwrap()
        .contains("direct effective Owner"));
    let (id, token) = hub.pair().await;
    hub.set_tier(&id, "owner").await;
    let (status, receipt) = hub
        .request(
            "POST",
            "/v1/tasks/drafts",
            Some(&token),
            Some("owner"),
            Some(&body),
        )
        .await;
    assert_eq!(status, 201, "{receipt}");
    let task = receipt["id"].as_str().unwrap();
    let (status, response) = hub
        .post_admin(
            &format!("/v1/tasks/{task}/trigger"),
            Some("manual"),
            Some("{}"),
        )
        .await;
    assert_eq!(status, 200, "{response}");
    assert_eq!(response["taskId"], task);
}
