//! The Web UI's Live control path against a real Harness: log in with the Web Admin Token
//! exactly as the login form does, then drive the same `GET`/`POST /v1/tasks/{id}/control`
//! requests `apps/web/src/api/client.ts` sends, with the HttpOnly cookie and same-origin
//! `Origin`. `MYRLET_REAL_HOLD=1` additionally keeps the Task paused-capable and the Hub up
//! (writing `web.json` with the URL and token, mode 0600) until a `release` file appears in
//! the kept directory, so a browser can be pointed at it.

use std::time::Duration;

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
            .body(format!("token={token}"))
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

    async fn status(&self, id: &str) -> Value {
        let reply = self
            .client
            .get(format!("{}/v1/tasks/{id}/control", self.origin))
            .header("Cookie", &self.cookie)
            .send()
            .await
            .expect("status");
        reply.json().await.expect("status json")
    }

    async fn send(&self, id: &str, request: Value) -> Value {
        let reply = self
            .client
            .post(format!("{}/v1/tasks/{id}/control", self.origin))
            .header("Cookie", &self.cookie)
            .header("Origin", &self.origin)
            .json(&request)
            .send()
            .await
            .expect("control");
        let status = reply.status();
        let body: Value = reply.json().await.unwrap_or(Value::Null);
        eprintln!(
            "[evidence] web POST {} -> {status} {}",
            request["operation"],
            super::env::short(&body)
        );
        body
    }
}

async fn web_live_control(kind: &'static str) {
    let mut env = RealEnv::start(kind, 1, "").await;
    // The initial Web Admin Token needs Local Root (UID 0); like the seeded Admin CLI
    // credential, provision a verifier while the Hub is stopped, then rotate it over the
    // ordinary Admin path so the token in use is Hub-issued.
    env.stop_hub();
    rusqlite::Connection::open(env.home.join("hub/hub.sqlite"))
        .and_then(|conn| {
            conn.execute(
                "UPDATE hub_settings SET web_admin_token_hash = ?1 WHERE singleton = 1",
                [myrlet_protocol::sha256_hex(b"seeded-web-token")],
            )
        })
        .expect("seed the Web Admin Token verifier");
    env.restart_hub().await;
    env.wait("Worker reconnected", LONG, || env.online().then_some(()));
    let rotated = env.cli().run(&["--json", "auth", "web-token", "rotate"]);
    let token = rotated["webAdminToken"]
        .as_str()
        .expect("web token")
        .to_owned();
    let id = env.submit("Web control", TICKS, &["--timeout-seconds", TIMEOUT]);
    env.wait_file_lines(&id, "ticks.txt", 2, LONG);
    let web = WebSession::login(&env, &token).await;

    if std::env::var_os("MYRLET_REAL_HOLD").is_some() {
        let info = json!({ "hubUrl": env.hub_url, "taskId": id, "token": token });
        let path = env.dir.path().join("web.json");
        std::fs::write(&path, info.to_string()).expect("web.json");
        std::fs::set_permissions(&path, std::os::unix::fs::PermissionsExt::from_mode(0o600))
            .expect("private web.json");
        eprintln!(
            "[evidence] {kind}: holding; browser details in {}",
            path.display()
        );
        let release = env.dir.path().join("release");
        env.wait("browser check released", Duration::from_secs(1_200), || {
            release.exists().then_some(())
        });
        // The browser may have left the Task paused.
        if web.status(&id).await["state"]["condition"] == "paused" {
            web.send(
                &id,
                json!({"requestId": "web-unhold", "operation": "resume"}),
            )
            .await;
        }
    }

    if env.status(&id) != "dispatched" {
        // The browser already drove the Task to its end.
        let after = web.status(&id).await;
        eprintln!(
            "[evidence] {kind}: Task ended during the browser check; status {}",
            super::env::short(&after)
        );
        settled_task_evidence(&env, &id).await;
        return;
    }
    let running = web.status(&id).await;
    eprintln!(
        "[evidence] {kind}: web status read: {}",
        super::env::short(&running["state"])
    );
    assert_eq!(running["outcome"], "accepted", "status: {running}");
    assert_eq!(running["operation"], "status");
    let pause = web
        .send(
            &id,
            json!({"requestId": "web-pause-1", "operation": "pause"}),
        )
        .await;
    assert_eq!(pause["outcome"], "accepted", "pause: {pause}");
    assert_eq!(web.status(&id).await["state"]["condition"], "paused");
    let append = web
        .send(
            &id,
            json!({"requestId": "web-append-1", "operation": "append",
                   "message": "Stop counting. Reply with only the word WEB-OK.", "delivery": "followUp"}),
        )
        .await;
    assert_eq!(
        (&append["outcome"], &append["reason"]),
        (&json!("accepted"), &json!("heldByWorker"))
    );
    let retry = web
        .send(
            &id,
            json!({"requestId": "web-append-1", "operation": "append",
                   "message": "Stop counting. Reply with only the word WEB-OK.", "delivery": "followUp"}),
        )
        .await;
    assert_eq!(
        retry["state"]["heldMessages"], 1,
        "a Retry is answered, not applied twice"
    );
    let resume = web
        .send(
            &id,
            json!({"requestId": "web-resume-1", "operation": "resume"}),
        )
        .await;
    assert_eq!(resume["outcome"], "accepted", "resume: {resume}");
    env.wait_finished(&id, LONG);
    let after = web.status(&id).await;
    eprintln!(
        "[evidence] {kind}: web status after Finish: {}",
        super::env::short(&after)
    );
    assert_eq!(
        (&after["outcome"], &after["reason"]),
        (&json!("rejected"), &json!("taskNotDispatched"))
    );
    settled_task_evidence(&env, &id).await;
}
per_harness!(web_live_control);
