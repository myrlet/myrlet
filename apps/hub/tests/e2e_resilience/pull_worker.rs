//! Self-driven pull-Worker lifecycle over direct HTTP CLI and stdio MCP: claim a Task
//! without a resident Worker daemon, report progress/result/links, and finish/fail.

use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use axum::response::IntoResponse;
use serde_json::{json, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

use crate::fixtures::{create_task, show, show_status};
use crate::harness::{binaries, cli, enroll_and_pair, record, register_capability, start_hub};

fn pull_cli_output(bin: &Path, home: &Path, hub_url: &str, args: &[&str]) -> std::process::Output {
    Command::new(bin)
        .args(args)
        .env("MYRLET_HOME", home)
        .env("MYRLET_HUB_URL", hub_url)
        .env_remove("MYRLET_ADMIN_TOKEN")
        .env_remove("MYRLET_CREDENTIAL_MODE")
        .stdin(Stdio::null())
        .output()
        .expect("run myrlet")
}

fn pull_cli(bin: &Path, home: &Path, hub_url: &str, args: &[&str]) -> Value {
    let output = pull_cli_output(bin, home, hub_url, args);
    assert!(
        output.status.success(),
        "myrlet {args:?} failed: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).expect("myrlet JSON stdout")
}

#[derive(Clone)]
struct LifecycleFailureProxy {
    hub_url: String,
    fail_next_lifecycle: Arc<AtomicBool>,
}

/// Forward every request to the real Hub, except the next lifecycle POST, which receives
/// an injected retryable `503` so claim retry recovery can be exercised end to end.
async fn forward_except_first_lifecycle(
    axum::extract::State(state): axum::extract::State<LifecycleFailureProxy>,
    request: axum::extract::Request,
) -> axum::response::Response {
    let (parts, body) = request.into_parts();
    let path = parts
        .uri
        .path_and_query()
        .map(std::string::ToString::to_string)
        .unwrap_or_else(|| "/".to_owned());
    if parts.uri.path().ends_with("/lifecycle")
        && state.fail_next_lifecycle.swap(false, Ordering::SeqCst)
    {
        return (
            axum::http::StatusCode::SERVICE_UNAVAILABLE,
            axum::Json(json!({
                "error": "ServiceUnavailable",
                "message": "injected lifecycle failure"
            })),
        )
            .into_response();
    }
    let bytes = axum::body::to_bytes(body, usize::MAX)
        .await
        .unwrap_or_default();
    let method = reqwest::Method::from_bytes(parts.method.as_str().as_bytes()).unwrap();
    let mut builder = reqwest::Client::new().request(method, format!("{}{}", state.hub_url, path));
    for (name, value) in &parts.headers {
        if matches!(
            name.as_str().to_ascii_lowercase().as_str(),
            "authorization" | "idempotency-key" | "content-type"
        ) {
            if let Ok(value) = value.to_str() {
                builder = builder.header(name.as_str(), value);
            }
        }
    }
    if !bytes.is_empty() {
        builder = builder.body(bytes.to_vec());
    }
    let response = builder.send().await.expect("forward request to Hub");
    let status = axum::http::StatusCode::from_u16(response.status().as_u16()).unwrap();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let bytes = response
        .bytes()
        .await
        .expect("read forwarded response")
        .to_vec();
    let mut reply = axum::response::Response::builder()
        .status(status)
        .body(axum::body::Body::from(bytes))
        .expect("forwarded response");
    if let Some(content_type) = content_type {
        if let Ok(value) = content_type.parse() {
            reply.headers_mut().insert("content-type", value);
        }
    }
    reply
}

async fn start_failing_lifecycle_proxy(hub_url: &str) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("bind proxy");
    let address = listener.local_addr().expect("proxy address");
    let state = LifecycleFailureProxy {
        hub_url: hub_url.to_owned(),
        fail_next_lifecycle: Arc::new(AtomicBool::new(true)),
    };
    let app = axum::Router::new()
        .fallback(forward_except_first_lifecycle)
        .with_state(state);
    tokio::spawn(async move { axum::serve(listener, app).await.expect("serve proxy") });
    format!("http://{address}")
}

fn worker_id(home: &Path) -> String {
    let text = std::fs::read_to_string(home.join("worker/credentials.json")).expect("worker creds");
    let document: Value = serde_json::from_str(&text).expect("credential json");
    document["credentials"]["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned()
}

fn priv_file(path: &Path, text: &str) {
    protocol::write_private_file_atomic(path, text.as_bytes()).expect("write private file");
}

#[tokio::test]
async fn direct_http_cli_completes_a_pull_worker_lifecycle() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let hub_home = directory.path().join("hub-home");
    let worker_home = directory.path().join("worker-home");
    protocol::ensure_private_dir(&hub_home).expect("hub home");
    protocol::ensure_private_dir(&worker_home).expect("worker home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &hub_home).await;
    let admin = cli(&cli_bin, &hub_home, &hub_url);
    let worker_cli = cli(&cli_bin, &worker_home, &hub_url);
    register_capability(&admin, "shell");

    enroll_and_pair(&worker_cli, &worker_bin, &worker_home, &hub_url);
    let id = worker_id(&worker_home);
    admin.run(&["--json", "approve", &format!("worker:{id}")]);

    let none = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "claim", "--capability", "shell"],
    );
    assert!(none.is_null(), "no eligible Task prints null: {none}");

    let task = create_task(&admin, "pull-cli", "Pull CLI task", "shell");
    let claim = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "claim", "--capability", "shell"],
    );
    assert_eq!(claim["taskId"], task.as_str());
    assert_eq!(
        show_status(&show(&admin, &task)),
        "running",
        "claim opens Round 1"
    );

    let task_dir = worker_home.join("worker/tasks").join(&task);
    let progress = json!({
        "progress": [{"index": 1, "title": "Work", "status": "done", "estimateMin": 5}]
    });
    priv_file(
        &task_dir.join("rounds/1/progress.json"),
        &progress.to_string(),
    );
    let reported = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "progress", &task],
    );
    assert_eq!(reported["operation"], "progress");
    assert_eq!(reported["hubConfirmed"], true);

    priv_file(
        &task_dir.join("result.md"),
        "plain result without heading\n",
    );
    let checked = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "result", &task, "--check"],
    );
    assert_eq!(checked["operation"], "result_check");
    assert_eq!(
        checked["warnings"][0],
        "the result does not start with a Markdown heading"
    );
    assert_eq!(
        checked["localSha256"],
        protocol::result_sha256("plain result without heading\n")
    );

    priv_file(&task_dir.join("result.md"), "# Direct CLI result\n");
    let synced = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "result", &task],
    );
    assert_eq!(synced["operation"], "result_sync");
    assert_eq!(synced["hubConfirmed"], true);

    let artifact_source = directory.path().join("report.txt");
    std::fs::write(&artifact_source, b"artifact bytes\n").expect("artifact source");
    let attached = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "attach", &task, artifact_source.to_str().unwrap()],
    );
    assert_eq!(attached["deliverableOutcome"], "confirmed");
    assert!(attached["artifactId"].as_str().unwrap().starts_with("art_"));

    let linked = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &[
            "--json",
            "link",
            &task,
            "https://example.test/pr/467",
            "--title",
            "PR 467",
        ],
    );
    assert_eq!(linked["deliverableOutcome"], "confirmed");
    assert!(linked["linkId"].as_str().unwrap().starts_with("lnk_"));

    let finished = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "finish", &task],
    );
    assert_eq!(finished.as_array().expect("receipts").len(), 2);

    let shown = show(&admin, &task);
    assert_eq!(show_status(&shown), "finished", "{shown}");
    let task_record = record(&shown).expect("task record");
    assert_eq!(
        task_record["deliverable"]["result"]["markdown"],
        "# Direct CLI result\n"
    );
    assert_eq!(
        task_record["deliverable"]["artifacts"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        task_record["deliverable"]["links"][0]["url"],
        "https://example.test/pr/467"
    );
    let round = admin.run(&["--json", "show", &task, "--round", "1"]);
    assert_eq!(round["knownSteps"], 1, "{round}");
    assert_eq!(round["completedSteps"], 1, "{round}");

    // A second Task fails through the ordered lifecycle contract.
    let failed_task = create_task(&admin, "pull-cli-fail", "Pull CLI fail", "shell");
    let claimed = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "claim", &failed_task, "--capability", "shell"],
    );
    assert_eq!(claimed["taskId"], failed_task.as_str());
    let _ = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &[
            "--json",
            "fail",
            &failed_task,
            "--diagnostic",
            "pull failure",
        ],
    );
    assert_eq!(show_status(&show(&admin, &failed_task)), "failed");

    // A third Task settles idle (auto policy advances to closing), then finishes.
    let idle_task = create_task(&admin, "pull-cli-idle", "Pull CLI idle", "shell");
    let _ = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "claim", &idle_task, "--capability", "shell"],
    );
    let settled = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "settle", &idle_task, "--idle"],
    );
    assert_eq!(settled.as_array().expect("receipt").len(), 1);
    let _ = pull_cli(
        &cli_bin,
        &worker_home,
        &hub_url,
        &["--json", "finish", &idle_task],
    );
    assert_eq!(show_status(&show(&admin, &idle_task)), "finished");

    // Give the Hub time to persist before the guard shuts it down cleanly.
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = &mut hub_guard;
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_http_cli_claim_retry_flushes_a_failed_begin() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let hub_home = directory.path().join("hub-home");
    let worker_home = directory.path().join("worker-home");
    protocol::ensure_private_dir(&hub_home).expect("hub home");
    protocol::ensure_private_dir(&worker_home).expect("worker home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &hub_home).await;
    let proxy_url = start_failing_lifecycle_proxy(&hub_url).await;
    let admin = cli(&cli_bin, &hub_home, &hub_url);
    register_capability(&admin, "shell");

    // Pair through the proxy so the Worker credential is bound to the proxy origin.
    let worker_cli = cli(&cli_bin, &worker_home, &proxy_url);
    enroll_and_pair(&worker_cli, &worker_bin, &worker_home, &proxy_url);
    admin.run(&[
        "--json",
        "approve",
        &format!("worker:{}", worker_id(&worker_home)),
    ]);
    let task = create_task(&admin, "pull-retry-begin", "Pull retry Begin", "shell");

    // The claim commits and the local record opens Round 1, but Begin receives a 503.
    let failed = pull_cli_output(
        &cli_bin,
        &worker_home,
        &proxy_url,
        &["--json", "claim", &task, "--capability", "shell"],
    );
    assert!(
        !failed.status.success(),
        "the injected Begin failure exits nonzero"
    );
    assert_eq!(show_status(&show(&admin, &task)), "starting");

    // Retrying the same claim must flush the persisted Begin before returning success.
    let retried = pull_cli(
        &cli_bin,
        &worker_home,
        &proxy_url,
        &["--json", "claim", &task, "--capability", "shell"],
    );
    assert_eq!(retried["taskId"], task.as_str());
    assert_eq!(show_status(&show(&admin, &task)), "running");

    let task_dir = worker_home.join("worker/tasks").join(&task);
    priv_file(
        &task_dir.join("rounds/1/progress.json"),
        &json!({
            "progress": [{"index": 1, "title": "Work", "status": "done", "estimateMin": 5}]
        })
        .to_string(),
    );
    let reported = pull_cli(
        &cli_bin,
        &worker_home,
        &proxy_url,
        &["--json", "progress", &task],
    );
    assert_eq!(reported["operation"], "progress");
    assert_eq!(reported["hubConfirmed"], true);
    let _ = &mut hub_guard;
}

#[tokio::test(flavor = "multi_thread")]
async fn direct_http_cli_claim_retry_reopens_a_missing_local_round() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let hub_home = directory.path().join("hub-home");
    let worker_home = directory.path().join("worker-home");
    protocol::ensure_private_dir(&hub_home).expect("hub home");
    protocol::ensure_private_dir(&worker_home).expect("worker home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &hub_home).await;
    let proxy_url = start_failing_lifecycle_proxy(&hub_url).await;
    let admin = cli(&cli_bin, &hub_home, &hub_url);
    register_capability(&admin, "shell");

    let worker_cli = cli(&cli_bin, &worker_home, &proxy_url);
    enroll_and_pair(&worker_cli, &worker_bin, &worker_home, &proxy_url);
    admin.run(&[
        "--json",
        "approve",
        &format!("worker:{}", worker_id(&worker_home)),
    ]);
    let task = create_task(
        &admin,
        "pull-retry-missing-round",
        "Pull retry Round",
        "shell",
    );

    let failed = pull_cli_output(
        &cli_bin,
        &worker_home,
        &proxy_url,
        &["--json", "claim", &task, "--capability", "shell"],
    );
    assert!(
        !failed.status.success(),
        "the injected Begin failure exits nonzero"
    );
    assert_eq!(show_status(&show(&admin, &task)), "starting");

    // Simulate a crash after `register_if_absent` persisted task.json but before Round 1
    // or its pending Begin was recorded. The retry must reopen Round 1 and reach the Hub.
    let task_dir = worker_home.join("worker/tasks").join(&task);
    let record_path = task_dir.join("task.json");
    let mut record: Value =
        serde_json::from_str(&std::fs::read_to_string(&record_path).expect("task record"))
            .expect("task record json");
    record["rounds"] = json!([]);
    record["lifecycle"] = json!({"nextSeq": 1, "pending": []});
    priv_file(&record_path, &record.to_string());

    let retried = pull_cli(
        &cli_bin,
        &worker_home,
        &proxy_url,
        &["--json", "claim", &task, "--capability", "shell"],
    );
    assert_eq!(retried["taskId"], task.as_str());
    assert_eq!(show_status(&show(&admin, &task)), "running");

    let persisted: Value =
        serde_json::from_str(&std::fs::read_to_string(&record_path).expect("task record"))
            .expect("task record json");
    assert_eq!(
        persisted["rounds"].as_array().expect("rounds").len(),
        1,
        "the retry reopens Round 1 locally"
    );
    priv_file(
        &task_dir.join("rounds/1/progress.json"),
        &json!({
            "progress": [{"index": 1, "title": "Work", "status": "done", "estimateMin": 5}]
        })
        .to_string(),
    );
    let reported = pull_cli(
        &cli_bin,
        &worker_home,
        &proxy_url,
        &["--json", "progress", &task],
    );
    assert_eq!(reported["operation"], "progress");
    assert_eq!(reported["hubConfirmed"], true);
    let _ = &mut hub_guard;
}

struct McpSession {
    child: tokio::process::Child,
    stdin: tokio::process::ChildStdin,
    stdout: BufReader<tokio::process::ChildStdout>,
}

impl McpSession {
    async fn start(cli_bin: &Path, home: &Path, hub_url: &str) -> Self {
        let mut child = tokio::process::Command::new(cli_bin)
            .arg("mcp")
            .env("MYRLET_HOME", home)
            .env("MYRLET_HUB_URL", hub_url)
            .env_remove("MYRLET_ADMIN_TOKEN")
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn myrlet mcp");
        let stdin = child.stdin.take().expect("mcp stdin");
        let stdout = BufReader::new(child.stdout.take().expect("mcp stdout"));
        Self {
            child,
            stdin,
            stdout,
        }
    }

    async fn request(&mut self, id: u64, method: &str, params: Option<Value>) -> Value {
        let mut request = json!({"jsonrpc": "2.0", "id": id, "method": method});
        if let Some(params) = params {
            request["params"] = params;
        }
        let mut line = serde_json::to_string(&request).unwrap();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await.unwrap();
        self.stdin.flush().await.unwrap();
        let mut response = String::new();
        tokio::time::timeout(
            Duration::from_secs(20),
            self.stdout.read_line(&mut response),
        )
        .await
        .expect("mcp response timeout")
        .expect("mcp read");
        serde_json::from_str(&response).expect("mcp JSON")
    }

    async fn call(&mut self, id: u64, name: &str, arguments: Value) -> Value {
        let response = self
            .request(
                id,
                "tools/call",
                Some(json!({"name": name, "arguments": arguments})),
            )
            .await;
        assert!(
            response.get("error").is_none() && response["result"]["isError"] != json!(true),
            "tool {name} failed: {response}"
        );
        let text = response["result"]["content"][0]["text"]
            .as_str()
            .expect("tool text");
        serde_json::from_str(text).unwrap_or_else(|_| json!(text))
    }

    async fn finish(mut self) {
        drop(self.stdin);
        let status = tokio::time::timeout(Duration::from_secs(10), self.child.wait())
            .await
            .expect("mcp exit timeout")
            .expect("mcp wait");
        assert!(status.success());
    }
}

#[tokio::test]
async fn stdio_mcp_worker_tools_complete_a_pull_lifecycle() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let hub_home = directory.path().join("hub-home");
    let worker_home = directory.path().join("worker-home");
    protocol::ensure_private_dir(&hub_home).expect("hub home");
    protocol::ensure_private_dir(&worker_home).expect("worker home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &hub_home).await;
    let admin = cli(&cli_bin, &hub_home, &hub_url);
    let worker_cli = cli(&cli_bin, &worker_home, &hub_url);
    register_capability(&admin, "shell");
    enroll_and_pair(&worker_cli, &worker_bin, &worker_home, &hub_url);
    admin.run(&[
        "--json",
        "approve",
        &format!("worker:{}", worker_id(&worker_home)),
    ]);
    let task = create_task(&admin, "pull-mcp", "Pull MCP task", "shell");

    let mut mcp = McpSession::start(&cli_bin, &worker_home, &hub_url).await;
    assert_eq!(
        mcp.request(
            1,
            "initialize",
            Some(json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "e2e", "version": "1"}}))
        )
        .await["result"]["serverInfo"]["name"],
        "myrlet"
    );
    let claimed = mcp
        .call(2, "myrlet_claim_task", json!({"capabilities": ["shell"]}))
        .await;
    assert_eq!(claimed["taskId"], task.as_str());
    assert_eq!(show_status(&show(&admin, &task)), "running");

    let progress = mcp
        .call(
            3,
            "myrlet_report_progress",
            json!({
                "task_id": task,
                "progress": [{"index": 1, "title": "Work", "status": "done", "estimateMin": 3}]
            }),
        )
        .await;
    assert_eq!(progress["roundNumber"], 1);

    let result = mcp
        .call(
            4,
            "myrlet_report_result",
            json!({"task_id": task, "text": "# Stdio MCP result"}),
        )
        .await;
    assert_eq!(result["taskId"], task.as_str());

    let link = mcp
        .call(
            5,
            "myrlet_register_link",
            json!({"task_id": task, "url": "https://example.test/pr/mcp", "title": "MCP"}),
        )
        .await;
    assert!(link["linkId"].as_str().unwrap().starts_with("lnk_"));

    let settled = mcp
        .call(
            6,
            "myrlet_settle_task",
            json!({"task_id": task, "outcome": "finished"}),
        )
        .await;
    assert_eq!(settled["receipts"].as_array().unwrap().len(), 2);
    mcp.finish().await;

    let shown = show(&admin, &task);
    assert_eq!(show_status(&shown), "finished", "{shown}");
    let task_record = record(&shown).expect("task record");
    assert_eq!(
        task_record["deliverable"]["result"]["markdown"],
        "# Stdio MCP result"
    );
    assert_eq!(
        task_record["deliverable"]["links"][0]["url"],
        "https://example.test/pr/mcp"
    );
    let _ = &mut hub_guard;
}
