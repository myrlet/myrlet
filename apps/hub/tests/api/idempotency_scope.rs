//! Idempotency keys are namespaced by CLI credential, the shared Web login, or one Worker.
//! A miss does not replay another caller's receipt, including the historical `admin` label.

use crate::common::*;

fn task_body(title: &str) -> String {
    json!({ "title": title, "prompt": "scope" }).to_string()
}

fn task_id(body: &Value) -> String {
    body["task"]["id"].as_str().unwrap().to_owned()
}

async fn issue_credential(hub: &Hub) -> (String, String) {
    let (status, approved) = hub.post_admin("/v1/admin/credentials", None, None).await;
    assert_eq!(status, 201, "{approved}");
    (
        approved["credentialId"].as_str().unwrap().to_owned(),
        approved["credential"].as_str().unwrap().to_owned(),
    )
}

async fn web_cookie(hub: &Hub) -> String {
    let (reply, events) = hub
        .store()
        .run_local_admin(
            protocol::LocalAdminCommand::WebTokenCreate,
            protocol::now_ms(),
        )
        .await
        .unwrap();
    hub.state().publish_events(events);
    let token = reply.web_admin_token.expect("web token");
    let http = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .unwrap();
    let response = http
        .post(format!("{}/v1/auth/web/login", hub.base))
        .header("Origin", &hub.base)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .body(format!("password={token}"))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 303, "web login");
    response
        .headers()
        .get_all("set-cookie")
        .iter()
        .filter_map(|value| value.to_str().ok())
        .find(|value| value.starts_with("myrlet_admin="))
        .expect("session cookie")
        .split(';')
        .next()
        .unwrap()
        .to_owned()
}

async fn post_web(hub: &Hub, path: &str, cookie: &str, key: &str, body: &str) -> (u16, Value) {
    let response = reqwest::Client::new()
        .post(format!("{}{path}", hub.base))
        .header("Cookie", cookie)
        .header("Origin", &hub.base)
        .header("Idempotency-Key", key)
        .body(body.to_string())
        .send()
        .await
        .unwrap();
    let status = response.status().as_u16();
    (status, response.json().await.unwrap_or(Value::Null))
}

#[tokio::test]
async fn cli_web_and_worker_scopes_do_not_share_idempotency_receipts() {
    let hub = start().await;
    let (_id_a, token_a) = issue_credential(&hub).await;
    let (_id_b, token_b) = issue_credential(&hub).await;
    let body = task_body("same");
    let other = task_body("different");

    let first = hub
        .post_admin_with(&token_a, "/v1/tasks", Some("shared-key"), Some(&body))
        .await;
    assert_eq!(first.0, 201, "{}", first.1);
    let first_id = task_id(&first.1);

    let replay = hub
        .post_admin_with(&token_a, "/v1/tasks", Some("shared-key"), Some(&body))
        .await;
    assert_eq!(replay.0, 201, "{}", replay.1);
    assert_eq!(task_id(&replay.1), first_id);

    let conflict = hub
        .post_admin_with(&token_a, "/v1/tasks", Some("shared-key"), Some(&other))
        .await;
    assert_eq!(conflict.0, 409, "{}", conflict.1);
    assert_eq!(conflict.1["error"], "IdempotencyConflict");

    // Same key and a different body is a new operation for the other credential.
    let second = hub
        .post_admin_with(&token_b, "/v1/tasks", Some("shared-key"), Some(&other))
        .await;
    assert_eq!(second.0, 201, "{}", second.1);
    let second_id = task_id(&second.1);
    assert_ne!(second_id, first_id);

    // Same body does not leak the first credential's receipt.
    let leaked = hub
        .post_admin_with(&token_b, "/v1/tasks", Some("shared-key"), Some(&body))
        .await;
    assert_eq!(leaked.0, 409, "{}", leaked.1);
    assert_ne!(
        leaked.1.get("task").and_then(|task| task.get("id")),
        Some(&json!(first_id))
    );

    let cookie = web_cookie(&hub).await;
    let web = post_web(&hub, "/v1/tasks", &cookie, "shared-key", &body).await;
    assert_eq!(web.0, 201, "{}", web.1);
    assert_ne!(task_id(&web.1), first_id);
    assert_ne!(task_id(&web.1), second_id);
    let web_replay = post_web(&hub, "/v1/tasks", &cookie, "shared-key", &body).await;
    assert_eq!(web_replay.0, 201, "{}", web_replay.1);
    assert_eq!(task_id(&web_replay.1), task_id(&web.1));

    let chat = hub
        .post_admin_with(
            &token_a,
            "/v1/spaces/general/messages",
            Some("chat-scope"),
            Some(r#"{"markdown":"from cli"}"#),
        )
        .await;
    assert_eq!(chat.0, 201, "{}", chat.1);
    assert_eq!(chat.1["senderKind"], "admin");
    let (web_chat_status, web_chat_body) = post_web(
        &hub,
        "/v1/spaces/general/messages",
        &cookie,
        "chat-scope",
        r#"{"markdown":"from web"}"#,
    )
    .await;
    assert_eq!(web_chat_status, 201, "{web_chat_body}");
    assert_eq!(web_chat_body["senderKind"], "admin");
    assert_ne!(web_chat_body["id"], chat.1["id"]);

    let (worker_id, worker_token) = hub.pair().await;
    hub.approve(&worker_id).await;
    hub.set_tier(&worker_id, "owner").await;
    let (other_worker, other_token) = hub.pair().await;
    hub.approve(&other_worker).await;
    hub.set_tier(&other_worker, "owner").await;

    let owned = hub
        .request(
            "POST",
            "/v1/tasks",
            Some(&worker_token),
            Some("worker-key"),
            Some(&body),
        )
        .await;
    assert_eq!(owned.0, 201, "{}", owned.1);
    assert_eq!(owned.1["task"]["ownerWorkerId"], worker_id);
    let owned_replay = hub
        .request(
            "POST",
            "/v1/tasks",
            Some(&worker_token),
            Some("worker-key"),
            Some(&body),
        )
        .await;
    assert_eq!(owned_replay.0, 201, "{}", owned_replay.1);
    assert_eq!(task_id(&owned_replay.1), task_id(&owned.1));
    let foreign = hub
        .request(
            "POST",
            "/v1/tasks",
            Some(&other_token),
            Some("worker-key"),
            Some(&body),
        )
        .await;
    assert_eq!(foreign.0, 201, "{}", foreign.1);
    assert_ne!(task_id(&foreign.1), task_id(&owned.1));
    assert_eq!(foreign.1["task"]["ownerWorkerId"], other_worker);
}
