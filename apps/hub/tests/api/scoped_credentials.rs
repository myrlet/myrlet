//! Scoped CLI/API credential tiers (`admin`, `owner`, `readonly`) on the wire.

#![allow(unused_imports)]

use std::time::Duration;

use serde_json::json;

use crate::common::{self, *};

async fn issue_credential(hub: &Hub, tier: &str, label: Option<&str>) -> (String, String, Value) {
    let mut body = json!({ "tier": tier });
    if let Some(label) = label {
        body["label"] = Value::String(label.to_string());
    }
    let (status, issued) = hub
        .post_admin("/v1/admin/credentials", None, Some(&body.to_string()))
        .await;
    assert_eq!(status, 201, "{issued}");
    (
        issued["credentialId"].as_str().unwrap().to_string(),
        issued["credential"].as_str().unwrap().to_string(),
        issued,
    )
}

async fn create_task(hub: &Hub, token: &str, key: &str) -> String {
    let (status, created) = hub
        .request(
            "POST",
            "/v1/tasks",
            Some(token),
            Some(key),
            Some(r#"{"title":"Scoped","prompt":"p"}"#),
        )
        .await;
    assert_eq!(status, 201, "{created}");
    created["task"]["id"].as_str().unwrap().to_string()
}

#[tokio::test]
async fn issuance_returns_self_identifying_token_tier_and_label_and_lists_them() {
    let hub = start().await;
    // Empty body keeps the Admin default.
    let (status, default_issued) = hub.post_admin("/v1/admin/credentials", None, None).await;
    assert_eq!(status, 201, "{default_issued}");
    assert_eq!(default_issued["tier"], "admin");
    assert!(default_issued.get("label").is_none());
    let default_id = default_issued["credentialId"].as_str().unwrap();
    let default_token = default_issued["credential"].as_str().unwrap();
    assert!(default_token.starts_with(&format!("{default_id}.")));
    assert_eq!(hub.get_as("/v1/snapshot", default_token).await.0, 200);

    let (owner_id, owner_token, owner_issued) =
        issue_credential(&hub, "owner", Some("ci bot")).await;
    assert_eq!(owner_issued["tier"], "owner");
    assert_eq!(owner_issued["label"], "ci bot");
    assert!(owner_token.starts_with(&format!("{owner_id}.")));
    let (readonly_id, readonly_token, readonly_issued) =
        issue_credential(&hub, "readonly", Some("metrics")).await;
    assert_eq!(readonly_issued["tier"], "readonly");
    assert_eq!(readonly_issued["label"], "metrics");

    let (status, listed) = hub.get_admin("/v1/admin/credentials").await;
    assert_eq!(status, 200, "{listed}");
    let credentials = listed["credentials"].as_array().unwrap();
    let owner = credentials
        .iter()
        .find(|entry| entry["credentialId"] == owner_id)
        .unwrap();
    assert_eq!(owner["tier"], "owner");
    assert_eq!(owner["label"], "ci bot");
    let readonly = credentials
        .iter()
        .find(|entry| entry["credentialId"] == readonly_id)
        .unwrap();
    assert_eq!(readonly["tier"], "readonly");
    assert_eq!(readonly["label"], "metrics");
    assert!(!listed.to_string().contains(&owner_token));
    assert!(!listed.to_string().contains(&readonly_token));

    // Oversized labels and invalid tiers are refused.
    let too_long = "x".repeat(65);
    let (status, body) = hub
        .post_admin(
            "/v1/admin/credentials",
            None,
            Some(&json!({ "label": too_long }).to_string()),
        )
        .await;
    assert_eq!(status, 400, "{body}");
    assert_eq!(body["field"], "label");
    let (status, _) = hub
        .post_admin(
            "/v1/admin/credentials",
            None,
            Some(r#"{"tier":"superuser"}"#),
        )
        .await;
    assert_eq!(status, 400);
}

#[tokio::test]
async fn readonly_credentials_read_every_global_view_and_are_refused_writes_and_admin_routes() {
    let hub = start().await;
    let (_, token, _) = issue_credential(&hub, "readonly", Some("monitor")).await;
    let task_id = create_task(&hub, ADMIN, "admin-task").await;
    let message_id = format!("msg_{}", "0".repeat(32));

    for path in [
        "/v1/snapshot".to_string(),
        "/v1/tasks".to_string(),
        format!("/v1/tasks/{task_id}"),
        format!("/v1/tasks/{task_id}/tree"),
        format!("/v1/tasks/{task_id}/eligibility"),
        format!("/v1/tasks/{task_id}/activity"),
        format!("/v1/tasks/{task_id}/rounds"),
        "/v1/workers".to_string(),
        "/v1/spaces".to_string(),
        "/v1/spaces/general".to_string(),
        "/v1/spaces/general/messages".to_string(),
        "/v1/inbox".to_string(),
        "/v1/inbox/summary".to_string(),
        "/v1/prompts".to_string(),
        "/v1/roles".to_string(),
        "/v1/capabilities".to_string(),
        "/v1/schedules".to_string(),
        "/v1/documents/hub:memory".to_string(),
        "/v1/documents/hub:memory/revisions".to_string(),
        "/v1/stats".to_string(),
        "/v1/stats/usage".to_string(),
        "/metrics".to_string(),
    ] {
        let (status, body) = hub.get_as(&path, &token).await;
        assert_eq!(status, 200, "readonly GET {path}: {body}");
    }
    let response = reqwest::Client::new()
        .get(format!("{}/v1/events", hub.base))
        .bearer_auth(&token)
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);

    for path in [
        "/v1/admin/credentials",
        "/v1/webhooks",
        "/v1/webhook-deliveries",
        "/v1/event-subscriptions",
        "/v1/settings/security-trust",
        "/v1/settings/runtime",
    ] {
        let (status, body) = hub.get_as(path, &token).await;
        assert_eq!(status, 403, "readonly GET {path}: {body}");
        assert_eq!(body["requiredTier"], "admin", "{path}: {body}");
        assert_eq!(body["currentTier"], "readonly", "{path}: {body}");
    }

    let write_cases: Vec<(&str, String, Option<&str>, Option<String>)> = vec![
        (
            "POST",
            "/v1/tasks".to_string(),
            Some("readonly-task"),
            Some(r#"{"title":"T","prompt":"p"}"#.to_string()),
        ),
        (
            "POST",
            format!("/v1/tasks/{task_id}/cancel"),
            Some("readonly-cancel"),
            Some("{}".to_string()),
        ),
        (
            "PATCH",
            format!("/v1/tasks/{task_id}"),
            Some("readonly-edit"),
            Some(r#"{"title":"T2"}"#.to_string()),
        ),
        (
            "POST",
            format!("/v1/tasks/{task_id}/control"),
            None,
            Some(r#"{"operation":"close","requestId":"r1"}"#.to_string()),
        ),
        (
            "POST",
            "/v1/schedules".to_string(),
            Some("readonly-schedule"),
            Some("{}".to_string()),
        ),
        (
            "PUT",
            "/v1/documents/hub:memory".to_string(),
            None,
            Some(r#"{"markdown":"x","expectedRevision":0}"#.to_string()),
        ),
        (
            "POST",
            "/v1/spaces/general/messages".to_string(),
            Some("readonly-chat"),
            Some(r#"{"markdown":"hi"}"#.to_string()),
        ),
        (
            "POST",
            "/v1/inbox".to_string(),
            Some("readonly-inbox"),
            Some(format!(r#"{{"markdown":"hi","taskId":"{task_id}"}}"#)),
        ),
        (
            "PATCH",
            format!("/v1/inbox/{message_id}"),
            Some("readonly-read"),
            Some(r#"{"read":true}"#.to_string()),
        ),
        (
            "POST",
            format!("/v1/inbox/{message_id}/answer"),
            Some("readonly-answer"),
            Some(r#"{"text":"ok"}"#.to_string()),
        ),
        ("DELETE", "/v1/capabilities/docker".to_string(), None, None),
        (
            "POST",
            "/v1/capabilities".to_string(),
            None,
            Some(r#"{"name":"docker","description":"d"}"#.to_string()),
        ),
    ];
    for (method, path, key, body) in write_cases {
        let (status, denied) = hub
            .request(method, &path, Some(&token), key, body.as_deref())
            .await;
        assert_eq!(status, 403, "readonly {method} {path}: {denied}");
        assert_eq!(
            denied["currentTier"], "readonly",
            "{method} {path}: {denied}"
        );
        assert!(
            denied.get("requiredTier").is_some(),
            "{method} {path}: {denied}"
        );
    }
}

#[tokio::test]
async fn owner_api_credential_coordinates_but_cannot_administer_or_act_as_a_worker() {
    let hub = start().await;
    let (owner_id, token, _) = issue_credential(&hub, "owner", Some("owner bot")).await;
    let task_id = create_task(&hub, &token, "owner-task").await;
    let message_id = format!("msg_{}", "0".repeat(32));

    // Owner API credentials can read globally and coordinate ordinary objects.
    assert_eq!(hub.get_as("/v1/snapshot", &token).await.0, 200);
    let (status, document) = hub
        .request(
            "PUT",
            "/v1/documents/hub:memory",
            Some(&token),
            None,
            Some(r##"{"markdown":"# Memory","expectedRevision":0}"##),
        )
        .await;
    assert_eq!(status, 200, "{document}");
    let (status, message) = hub
        .request(
            "POST",
            "/v1/spaces/general/messages",
            Some(&token),
            Some("owner-chat"),
            Some(r#"{"markdown":"coordinating"}"#),
        )
        .await;
    assert_eq!(status, 201, "{message}");

    // Admin-only routes reject the owner API credential.
    for (method, path, key, body) in [
        ("GET", "/v1/admin/credentials", None, None),
        (
            "POST",
            "/v1/admin/credentials",
            None,
            Some(r#"{"tier":"readonly"}"#),
        ),
        (
            "DELETE",
            &format!("/v1/admin/credentials/{owner_id}"),
            None,
            None,
        ),
        ("GET", "/v1/webhooks", None, None),
        ("GET", "/v1/settings/runtime", None, None),
        (
            "POST",
            "/v1/capabilities",
            None,
            Some(r#"{"name":"x","description":"d"}"#),
        ),
    ] {
        let (status, denied) = hub.request(method, path, Some(&token), key, body).await;
        assert_eq!(status, 403, "owner {method} {path}: {denied}");
        assert_eq!(denied["requiredTier"], "admin", "{method} {path}: {denied}");
        assert_eq!(denied["currentTier"], "owner", "{method} {path}: {denied}");
    }

    // The owner API credential is not a Worker: it cannot send Inbox messages or withdraw,
    // and only Admin sets the shared read marker.
    let (status, _) = hub
        .request(
            "POST",
            "/v1/inbox",
            Some(&token),
            Some("owner-inbox-send"),
            Some(&format!(r#"{{"markdown":"hi","taskId":"{task_id}"}}"#)),
        )
        .await;
    assert_eq!(status, 403);
    let (status, denied) = hub
        .request(
            "PATCH",
            &format!("/v1/inbox/{message_id}"),
            Some(&token),
            Some("owner-inbox-read"),
            Some(r#"{"read":true}"#),
        )
        .await;
    assert_eq!(status, 403, "{denied}");
    assert_eq!(denied["requiredTier"], "admin", "{denied}");
    assert_eq!(denied["currentTier"], "owner", "{denied}");
    let (status, _) = hub
        .request(
            "POST",
            "/v1/worker/claim",
            Some(&token),
            None,
            Some(&format!(r#"{{"taskId":"{task_id}","slotId":"slot-1"}}"#)),
        )
        .await;
    assert_eq!(status, 401);
    let refused = tokio::time::timeout(Duration::from_secs(2), hub.connect_with(&token))
        .await
        .unwrap();
    assert!(
        refused.is_err(),
        "an owner API credential cannot open Worker WSS"
    );
}

#[tokio::test]
async fn revoking_owner_and_readonly_credentials_rejects_stale_tokens() {
    let hub = start().await;
    let (owner_id, owner_token, _) = issue_credential(&hub, "owner", Some("owner")).await;
    let (readonly_id, readonly_token, _) =
        issue_credential(&hub, "readonly", Some("readonly")).await;
    let (_admin_id, admin_token, _) = issue_credential(&hub, "admin", Some("independent")).await;

    for token in [&owner_token, &readonly_token, &admin_token] {
        let (status, body) = hub.get_as("/v1/snapshot", token).await;
        assert_eq!(status, 200, "{body}");
    }

    for id in [&owner_id, &readonly_id] {
        let revoked = hub
            .delete_admin(&format!("/v1/admin/credentials/{id}"))
            .await;
        assert_eq!(revoked.0, 204, "{}", revoked.1);
    }
    for token in [&owner_token, &readonly_token] {
        for path in ["/v1/snapshot", "/v1/tasks", "/v1/events"] {
            let (status, body) = hub.get_as(path, token).await;
            assert_eq!(status, 401, "revoked GET {path}: {body}");
            assert_eq!(body["error"], "Unauthorized", "{path}: {body}");
        }
        let write = hub
            .request(
                "POST",
                "/v1/capabilities",
                Some(token),
                None,
                Some(r#"{"name":"stale","description":"d"}"#),
            )
            .await;
        assert_eq!(write.0, 401, "revoked write: {}", write.1);
    }

    // Revoking one credential never invalidates an independent issued credential.
    assert_eq!(hub.get_as("/v1/snapshot", &admin_token).await.0, 200);
    assert_eq!(hub.get_admin("/v1/snapshot").await.0, 200);
}
