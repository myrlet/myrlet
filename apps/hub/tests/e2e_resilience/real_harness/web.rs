//! Web observation against a real Harness: log in with the Web Admin Token exactly as the
//! login form does, observe Task detail without a live-control panel, and confirm the
//! removed `GET /v1/tasks/{id}/control` read no longer exists. Append remains an ordinary
//! CLI/Hub operation; the Web detail page neither polls nor mutates it.

use serde_json::{json, Value};

use super::env::RealEnv;
use super::evidence::settled_task_evidence;
use super::interaction::{LONG, TICKS, TIMEOUT};
use super::per_harness;

struct WebSession {
    client: reqwest::Client,
    origin: String,
    cookie: String,
}

impl WebSession {
    async fn login(env: &RealEnv, token: &str) -> Self {
        let client = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("client");
        let page = client.get(&env.hub_url).send().await.expect("index");
        let html = page.text().await.unwrap_or_default();
        eprintln!(
            "[evidence] {}: GET / serves the embedded UI: {}",
            env.kind,
            html.contains("<html") || html.contains("<!doctype") || html.contains("<!DOCTYPE")
        );
        let response = client
            .post(format!("{}/v1/auth/web/login", env.hub_url))
            .header("Origin", &env.hub_url)
            .header("Content-Type", "application/x-www-form-urlencoded")
            .body(format!("password={token}"))
            .send()
            .await
            .expect("web login");
        let cookie = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .find_map(|value| value.to_str().ok())
            .and_then(|value| value.split(';').next())
            .expect("the login sets the Web Admin cookie")
            .to_owned();
        eprintln!("[evidence] {}: web login {}", env.kind, response.status());
        Self {
            client,
            origin: env.hub_url.clone(),
            cookie,
        }
    }

    /// The read-only Task detail observation the Web UI performs.
    async fn task(&self, id: &str) -> Value {
        let reply = self
            .client
            .get(format!("{}/v1/tasks/{id}", self.origin))
            .header("Cookie", &self.cookie)
            .send()
            .await
            .expect("task detail");
        reply.json().await.expect("task detail json")
    }

    /// The removed live-status read: it must not be a route.
    async fn control_get(&self, id: &str) -> u16 {
        self.client
            .get(format!("{}/v1/tasks/{id}/control", self.origin))
            .header("Cookie", &self.cookie)
            .send()
            .await
            .expect("control GET")
            .status()
            .as_u16()
    }

    async fn append(&self, id: &str, request: Value) -> Value {
        let reply = self
            .client
            .post(format!("{}/v1/tasks/{id}/control", self.origin))
            .header("Cookie", &self.cookie)
            .header("Origin", &self.origin)
            .json(&request)
            .send()
            .await
            .expect("append");
        let status = reply.status();
        let body: Value = reply.json().await.unwrap_or(Value::Null);
        eprintln!(
            "[evidence] web POST append -> {status} {}",
            super::env::short(&body)
        );
        body
    }
}

async fn web_detail_observation(kind: &'static str) {
    let mut env = RealEnv::start(kind, 1).await;
    // The initial Web Admin Token needs Local Root (UID 0); like the seeded Admin CLI
    // credential, provision a verifier while the Hub is stopped, then rotate it over the
    // ordinary Admin path so the token in use is Hub-issued.
    env.stop_hub();
    rusqlite::Connection::open(env.home.join("hub/hub.sqlite"))
        .and_then(|conn| {
            conn.execute(
                "UPDATE hub_settings SET web_admin_token_hash = ?1 WHERE singleton = 1",
                [protocol::sha256_hex(b"seeded-web-token")],
            )
        })
        .expect("seed the Web Admin Token verifier");
    env.restart_hub().await;
    env.wait("Worker reconnected", LONG, || env.online().then_some(()));
    let rotated = env.cli().run(&["--json", "rotate", "webtoken"]);
    let token = rotated["webAdminToken"]
        .as_str()
        .expect("web token")
        .to_owned();
    let id = env.submit("Web observation", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&id, "ticks.txt", 2, LONG);
    let web = WebSession::login(&env, &token).await;

    // The detail read carries Task and Delivery facts, never a live-control state.
    let detail = web.task(&id).await;
    let task = &detail["task"];
    assert_eq!(task["status"], "running", "detail: {detail}");
    assert!(
        task.get("control").is_none(),
        "Task detail has no live-control state"
    );
    assert_eq!(
        task["rounds"]["current"], 1,
        "the open Round is projected on the Task: {detail}"
    );
    eprintln!(
        "[evidence] {kind}: web detail observation: status {} activityCount {} round {}",
        task["status"], task["activityCount"], task["rounds"]["current"]
    );

    // The read-only status route is gone; the Web UI cannot poll it.
    assert_eq!(web.control_get(&id).await, 405);

    // Append is still an ordinary Hub operation with request-ID dedupe, not a Web control UI.
    let request = json!({
        "requestId": "web-append-1", "operation": "append",
        "message": "Also include WEB-OK in your final reply.", "delivery": "followUp"
    });
    let append = web.append(&id, request.clone()).await;
    assert!(
        super::interaction::active_follow_up(kind, &append),
        "append: {append}"
    );
    let retry = web.append(&id, request).await;
    assert_eq!(
        (retry["outcome"].clone(), retry["reason"].clone()),
        (append["outcome"].clone(), append["reason"].clone()),
        "a repeated request ID is answered, not applied twice"
    );

    env.control(&["cancel", &id]);
    env.wait("Task terminal", LONG, || {
        matches!(env.status(&id).as_str(), "cancelled" | "finished").then_some(())
    });
    assert_eq!(web.control_get(&id).await, 405);
    settled_task_evidence(&env, &id).await;
}
per_harness!(web_detail_observation);
