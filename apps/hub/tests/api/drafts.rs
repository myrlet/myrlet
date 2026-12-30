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
async fn a_title_only_draft_can_be_edited_and_then_triggered() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft"),
            Some(&json!({ "title": "Not ready", "prompt": "" }).to_string()),
        )
        .await;
    let task_id = created.1["id"].as_str().unwrap().to_string();
    // A draft with a blank prompt is saved; an edit supplies the executable prompt.
    let edited = hub
        .request_with(
            "PATCH",
            &format!("/v1/tasks/{task_id}"),
            Some(ADMIN),
            Some("fill"),
            Some(&json!({ "prompt": "do it now" }).to_string()),
            None,
        )
        .await;
    assert_eq!(edited.0, 200, "{}", edited.1);
    let released = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/trigger"),
            Some("release-1"),
            Some("{}"),
        )
        .await;
    assert_eq!(released.0, 200, "{}", released.1);
    assert_eq!(released.1["status"], "queued");
    // Scheduling fields were removed from TaskDefinition and are refused on a draft too.
    let schedule_body = json!({
        "title": "scheduled", "prompt": "p", "triggerAtMs": protocol::now_ms() + 60_000
    })
    .to_string();
    let refused = hub
        .post_admin("/v1/tasks/drafts", Some("sched"), Some(&schedule_body))
        .await;
    assert_eq!(refused.0, 400, "{}", refused.1);
    let repeat_body = json!({ "title": "repeat", "prompt": "p", "repeat": true }).to_string();
    let refused = hub
        .post_admin("/v1/tasks/drafts", Some("rep"), Some(&repeat_body))
        .await;
    assert_eq!(refused.0, 400, "{}", refused.1);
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
    assert!(released.1.get("nextDraftId").is_none());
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
async fn an_owner_tier_worker_can_trigger_any_draft_and_a_worker_tier_cannot() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft"),
            Some(&json!({ "title": "Owner trigger", "prompt": "p" }).to_string()),
        )
        .await;
    let task_id = created.1["id"].as_str().unwrap().to_string();
    let (owner_id, owner_token, _socket, _conn) = hub.enrolled().await;
    hub.set_tier(&owner_id, "owner").await;
    // Task Owner assignment is not an authorization boundary; the owner tier coordinates
    // the draft regardless of who submitted it.
    let edited = hub
        .request(
            "PATCH",
            &format!("/v1/tasks/{task_id}"),
            Some(&owner_token),
            Some("owner-edit"),
            Some(&json!({ "prompt": "updated" }).to_string()),
        )
        .await;
    assert_eq!(edited.0, 200, "{}", edited.1);
    let triggered = hub
        .request(
            "POST",
            &format!("/v1/tasks/{task_id}/trigger"),
            Some(&owner_token),
            Some("owner-trigger"),
            Some("{}"),
        )
        .await;
    assert_eq!(triggered.0, 200, "{}", triggered.1);
    assert_eq!(triggered.1["taskId"], task_id);
    assert!(
        triggered.1.get("nextDraftId").is_none(),
        "no successor draft exists"
    );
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
async fn schedules_are_created_and_edited_over_http_with_owner_or_admin_authority() {
    let hub = start().await;
    let (owner_id, owner_token, _socket, _conn) = hub.enrolled().await;
    hub.set_tier(&owner_id, "owner").await;
    let (worker_id, worker_token) = hub.pair().await;
    hub.approve(&worker_id).await;
    let definition = json!({ "title": "Scheduled work", "prompt": "do it" });
    let body = json!({
        "name": "hourly",
        "definition": definition,
        "nextTriggerAtMs": protocol::now_ms() + 60_000,
        "repeatEverySeconds": 3600,
    })
    .to_string();
    // A Worker-tier credential cannot write a Schedule.
    let denied = hub
        .request(
            "POST",
            "/v1/schedules",
            Some(&worker_token),
            None,
            Some(&body),
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    // An owner-tier Worker creates one; no Task or draft is created.
    let created = hub
        .request(
            "POST",
            "/v1/schedules",
            Some(&owner_token),
            Some("schedule-create"),
            Some(&body),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let schedule_id = created.1["id"].as_str().unwrap().to_string();
    assert_eq!(created.1["name"], "hourly");
    assert_eq!(created.1["enabled"], true);
    assert_eq!(hub.get_admin("/v1/tasks").await.1["totalTasks"], 0);
    // Pause, resume, retime, and delete operate on the Schedule record.
    let paused = hub
        .request(
            "PATCH",
            &format!("/v1/schedules/{schedule_id}"),
            Some(&owner_token),
            Some("schedule-pause"),
            Some(r#"{"enabled":false}"#),
        )
        .await;
    assert_eq!(paused.0, 200, "{}", paused.1);
    assert_eq!(paused.1["enabled"], false);
    let paused_read = hub.get_admin(&format!("/v1/schedules/{schedule_id}")).await;
    assert_eq!(paused_read.0, 200, "{}", paused_read.1);
    assert_eq!(paused_read.1["enabled"], false);
    let resumed = hub
        .request(
            "PATCH",
            &format!("/v1/schedules/{schedule_id}"),
            Some(&owner_token),
            Some("schedule-resume"),
            Some(r#"{"enabled":true}"#),
        )
        .await;
    assert_eq!(resumed.0, 200, "{}", resumed.1);
    assert_eq!(resumed.1["enabled"], true);
    assert_eq!(resumed.1["id"], schedule_id.as_str());
    assert_eq!(resumed.1["repeatEverySeconds"], 3600);
    assert_eq!(resumed.1["definition"]["title"], definition["title"]);
    assert_eq!(resumed.1["definition"]["prompt"], definition["prompt"]);
    assert_eq!(hub.get_admin("/v1/tasks").await.1["totalTasks"], 0);
    let listed = hub.get_as("/v1/schedules", &owner_token).await;
    assert_eq!(listed.0, 200, "{}", listed.1);
    assert_eq!(listed.1["schedules"].as_array().unwrap().len(), 1);
    let deleted = hub
        .request(
            "DELETE",
            &format!("/v1/schedules/{schedule_id}"),
            Some(&owner_token),
            Some("schedule-delete"),
            None,
        )
        .await;
    assert_eq!(deleted.0, 200, "{}", deleted.1);
    assert_eq!(deleted.1["removed"], true);
    // A malformed Schedule id is InvalidInput before lookup.
    let bad = hub.get_admin("/v1/schedules/not-an-id").await;
    assert_eq!(bad.0, 400, "{}", bad.1);
}

#[tokio::test]
async fn schedule_creation_rejects_invalid_recurrence_and_unsupported_cron_fields() {
    let hub = start().await;
    let definition = json!({ "title": "Scheduled work", "prompt": "do it" });
    let trigger = protocol::now_ms() + 60_000;
    let cases = [
        (
            "cron",
            json!({
                "name": "unsupported cron",
                "definition": definition,
                "nextTriggerAtMs": trigger,
                "cron": "*/5 * * * *",
            }),
            "BadRequest",
        ),
        (
            "zero-repeat",
            json!({
                "name": "zero repeat",
                "definition": definition,
                "nextTriggerAtMs": trigger,
                "repeatEverySeconds": 0,
            }),
            "InvalidInput",
        ),
        (
            "long-repeat",
            json!({
                "name": "too long",
                "definition": definition,
                "nextTriggerAtMs": trigger,
                "repeatEverySeconds": protocol::MAX_SCHEDULE_INTERVAL_SECONDS + 1,
            }),
            "InvalidInput",
        ),
        (
            "negative-trigger",
            json!({
                "name": "before epoch",
                "definition": definition,
                "nextTriggerAtMs": -1,
            }),
            "InvalidInput",
        ),
    ];
    for (key, body, error) in cases {
        let response = hub
            .post_admin("/v1/schedules", Some(key), Some(&body.to_string()))
            .await;
        assert_eq!(response.0, 400, "{key}: {}", response.1);
        assert_eq!(response.1["error"], error, "{key}: {}", response.1);
        if key == "cron" {
            assert_eq!(response.1["field"], "cron");
            assert!(response.1["message"]
                .as_str()
                .unwrap()
                .contains("unknown field `cron`"));
        }
    }
    assert_eq!(
        hub.get_admin("/v1/schedules").await.1["schedules"],
        json!([])
    );
}

#[tokio::test]
async fn schedule_templates_reject_static_handle_and_role_on_create_and_update() {
    let hub = start().await;
    let trigger = protocol::now_ms() + 60_000;
    let cases = [
        (
            "handle",
            "scheduled-work",
            "handle applies only to Task submission, not Schedule capture",
        ),
        (
            "role",
            "reviewer",
            "role applies only to Task submission, not Schedule capture",
        ),
    ];

    for (field, value, expected_message) in cases {
        let definition = json!({
            "title": "Static template",
            "prompt": "do it",
            field: value,
        });
        let body = json!({
            "name": field,
            "definition": definition,
            "nextTriggerAtMs": trigger,
        })
        .to_string();
        let response = hub
            .post_admin("/v1/schedules", Some(field), Some(&body))
            .await;
        assert_eq!(response.0, 400, "{field}: {}", response.1);
        assert_eq!(response.1["error"], "InvalidInput", "{field}");
        assert_eq!(response.1["message"], expected_message, "{field}");
    }
    assert_eq!(
        hub.get_admin("/v1/schedules").await.1["schedules"],
        json!([])
    );

    let body = json!({
        "name": "Editable schedule",
        "definition": { "title": "Editable", "prompt": "do it" },
        "nextTriggerAtMs": trigger,
    })
    .to_string();
    let created = hub
        .post_admin("/v1/schedules", Some("valid-schedule"), Some(&body))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let schedule_id = created.1["id"].as_str().unwrap().to_string();
    let original = created.1.clone();

    for (field, value, expected_message) in cases {
        let body = json!({
            "definition": {
                "title": "Static template",
                "prompt": "do it",
                field: value,
            }
        })
        .to_string();
        let response = hub
            .request(
                "PATCH",
                &format!("/v1/schedules/{schedule_id}"),
                Some(ADMIN),
                Some(&format!("reject-{field}")),
                Some(&body),
            )
            .await;
        assert_eq!(response.0, 400, "{field}: {}", response.1);
        assert_eq!(response.1["error"], "InvalidInput", "{field}");
        assert_eq!(response.1["message"], expected_message, "{field}");
    }
    assert_eq!(
        hub.get_admin(&format!("/v1/schedules/{schedule_id}"))
            .await
            .1,
        original
    );
}

#[tokio::test]
async fn schedule_reads_require_owner_tier_and_idempotent_create_replays() {
    let hub = start().await;
    let (worker_id, worker_token) = hub.pair().await;
    hub.approve(&worker_id).await;
    let body = json!({
        "name": "tier",
        "definition": { "title": "T", "prompt": "p" },
        "nextTriggerAtMs": protocol::now_ms() + 60_000,
    })
    .to_string();
    // Worker tier cannot create or read Schedules, even in general.
    let denied = hub
        .request(
            "POST",
            "/v1/schedules",
            Some(&worker_token),
            Some("w"),
            Some(&body),
        )
        .await;
    assert_eq!(denied.0, 403, "{}", denied.1);
    let created = hub
        .post_admin("/v1/schedules", Some("idem"), Some(&body))
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let schedule_id = created.1["id"].as_str().unwrap();
    let replay = hub
        .post_admin("/v1/schedules", Some("idem"), Some(&body))
        .await;
    assert_eq!(replay.0, 201, "{}", replay.1);
    assert_eq!(replay.1["id"], schedule_id);
    let list_denied = hub.get_as("/v1/schedules", &worker_token).await;
    assert_eq!(list_denied.0, 403, "{}", list_denied.1);
    let get_denied = hub
        .get_as(&format!("/v1/schedules/{schedule_id}"), &worker_token)
        .await;
    assert_eq!(get_denied.0, 403, "{}", get_denied.1);
}

#[tokio::test]
async fn triggering_an_incomplete_draft_rejects_invalid_input_and_preserves_it() {
    let hub = start().await;
    let created = hub
        .post_admin(
            "/v1/tasks/drafts",
            Some("draft-incomplete"),
            Some(&json!({ "title": "Blank", "prompt": "" }).to_string()),
        )
        .await;
    assert_eq!(created.0, 201, "{}", created.1);
    let task_id = created.1["id"].as_str().unwrap().to_string();
    let refused = hub
        .post_admin(
            &format!("/v1/tasks/{task_id}/trigger"),
            Some("release-blank"),
            Some("{}"),
        )
        .await;
    assert_eq!(refused.0, 400, "{}", refused.1);
    assert_eq!(refused.1["error"], "InvalidInput", "{}", refused.1);
    let shown = hub.get_admin(&format!("/v1/tasks/{task_id}")).await;
    assert_eq!(shown.1["task"]["status"], "draft");
    assert_eq!(hub.get_admin("/v1/tasks").await.1["totalTasks"], 1);
}
