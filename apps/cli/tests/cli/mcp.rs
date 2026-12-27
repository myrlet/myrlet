//! `myrlet mcp`: stdio JSON-RPC frames, tool schemas, and client-backed tool calls.

use std::collections::BTreeSet;
use std::process::{ExitStatus, Stdio};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command};

use crate::support::*;

const TASK_ID: &str = "R1DX502S605EFK24";
const DEPENDENCY_ID: &str = "VDEF9MW1430B91M0";
const MESSAGE_ID: &str = "msg_0123456789abcdef0123456789abcdef";

struct McpSession {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    stderr: ChildStderr,
}

impl McpSession {
    async fn start(url: &str) -> Self {
        Self::start_with_env(url, &[]).await
    }

    async fn start_with_env(url: &str, extras: &[(&str, &str)]) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_myrlet"));
        command
            .arg("mcp")
            .env("MYRLET_HUB_URL", url)
            .env("MYRLET_ADMIN_TOKEN", "admin-token")
            .env_remove("MYRLET_CREDENTIAL_MODE")
            .env_remove("MYRLET_HOME")
            .env_remove("MYRLET_HUB_CA_FILE");
        for (key, value) in extras {
            command.env(key, value);
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .expect("spawn myrlet mcp");
        let stdin = child.stdin.take().unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        let stderr = child.stderr.take().unwrap();
        Self {
            child,
            stdin,
            stdout,
            stderr,
        }
    }

    async fn send(&mut self, value: &Value) {
        let mut line = serde_json::to_string(value).unwrap();
        line.push('\n');
        self.stdin.write_all(line.as_bytes()).await.unwrap();
        self.stdin.flush().await.unwrap();
    }

    async fn send_raw(&mut self, line: &str) {
        self.stdin.write_all(line.as_bytes()).await.unwrap();
        self.stdin.flush().await.unwrap();
    }

    async fn recv(&mut self) -> Value {
        let mut line = String::new();
        let read = tokio::time::timeout(Duration::from_secs(10), self.stdout.read_line(&mut line))
            .await
            .expect("timed out waiting for an MCP response");
        assert!(read.unwrap() > 0, "myrlet mcp closed stdout unexpectedly");
        serde_json::from_str(&line)
            .unwrap_or_else(|error| panic!("stdout line is not JSON ({error}): {line:?}"))
    }

    async fn request(&mut self, id: Value, method: &str, params: Option<Value>) -> Value {
        let mut request = json!({ "jsonrpc": "2.0", "id": id, "method": method });
        if let Some(params) = params {
            request["params"] = params;
        }
        self.send(&request).await;
        self.recv().await
    }

    async fn notify(&mut self, method: &str) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method }))
            .await;
    }

    async fn notify_with_params(&mut self, method: &str, params: Value) {
        self.send(&json!({ "jsonrpc": "2.0", "method": method, "params": params }))
            .await;
    }

    async fn initialize(&mut self) -> Value {
        let response = self
            .request(
                json!(1),
                "initialize",
                Some(json!({
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": { "name": "myrlet-test", "version": "1" }
                })),
            )
            .await;
        self.notify("notifications/initialized").await;
        response
    }

    async fn call(&mut self, id: Value, name: &str, arguments: Value) -> Value {
        self.request(
            id,
            "tools/call",
            Some(json!({ "name": name, "arguments": arguments })),
        )
        .await
    }

    async fn finish(mut self) -> (ExitStatus, String) {
        drop(self.stdin);
        let status = tokio::time::timeout(Duration::from_secs(10), self.child.wait())
            .await
            .expect("timed out waiting for myrlet mcp to exit")
            .unwrap();
        let mut extra_stdout = String::new();
        let _ = self.stdout.read_to_string(&mut extra_stdout).await;
        assert!(
            extra_stdout.is_empty(),
            "unexpected extra stdout after responses: {extra_stdout:?}"
        );
        let mut stderr = String::new();
        self.stderr.read_to_string(&mut stderr).await.unwrap();
        (status, stderr)
    }
}

fn assert_tool_ok(response: &Value) -> Value {
    assert!(
        response.get("error").is_none(),
        "unexpected JSON-RPC error: {response}"
    );
    let result = &response["result"];
    assert_ne!(result["isError"], json!(true), "tool failed: {result}");
    let text = result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("tool result has no text content: {result}"));
    serde_json::from_str(text)
        .unwrap_or_else(|error| panic!("tool result text is not JSON ({error}): {text:?}"))
}

fn non_event_requests(hub: &Hub) -> Vec<Recorded> {
    hub.all()
        .into_iter()
        .filter(|request| !request.path.starts_with("/v1/events"))
        .collect()
}

fn assert_tool_error(response: &Value) -> String {
    assert!(
        response.get("error").is_none(),
        "tool failures must use result.isError, got: {response}"
    );
    let result = &response["result"];
    assert_eq!(
        result["isError"],
        json!(true),
        "expected tool error: {result}"
    );
    result["content"][0]["text"]
        .as_str()
        .unwrap_or_else(|| panic!("tool error has no text content: {result}"))
        .to_owned()
}

#[tokio::test]
async fn mcp_initialize_lists_tools_and_reports_protocol_and_hub_errors() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;

    let init = mcp.initialize().await;
    assert_eq!(init["id"], 1);
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    assert_eq!(init["result"]["serverInfo"]["name"], "myrlet");
    assert!(init["result"]["capabilities"]["tools"].is_object());
    assert_eq!(init["result"]["capabilities"]["logging"], json!({}));
    assert!(init["result"]["capabilities"].get("events").is_none());
    let instructions = init["result"]["instructions"]
        .as_str()
        .expect("initialize instructions string");
    assert!(instructions.contains("doc:space:<space>:memory"));
    assert!(instructions.contains("doc:space:<space>:board"));
    assert!(instructions.contains("notifications/message"));
    assert!(instructions.contains("webhooks"));
    assert!(instructions.contains("watch"));
    assert!(instructions.contains("best-effort"));
    assert!(instructions.contains("myrlet_owner_brief"));
    assert!(instructions.contains("myrlet_show_task"));
    assert!(instructions.contains("myrlet_list_tasks"));

    // The initialized notification emitted no response; ping answers with its own id.
    let pong = mcp.request(json!("ping-2"), "ping", None).await;
    assert_eq!(pong["id"], "ping-2");
    assert_eq!(pong["result"], json!({}));

    // The advertised logging capability accepts a minimal setLevel request.
    let set_level = mcp
        .request(
            json!("log-1"),
            "logging/setLevel",
            Some(json!({"level": "info"})),
        )
        .await;
    assert_eq!(set_level["id"], "log-1");
    assert_eq!(set_level["result"], json!({}));
    for params in [json!({}), json!({"level": "verbose"}), json!({"level": 1})] {
        let invalid_level = mcp
            .request(json!("log-invalid"), "logging/setLevel", Some(params))
            .await;
        assert_eq!(invalid_level["error"]["code"], -32602, "{invalid_level}");
    }

    // The negotiated 2025-03-26 protocol requires receiving JSON-RPC batches.
    mcp.send(&json!([
        { "jsonrpc": "2.0", "id": "batch-ping", "method": "ping" },
        { "jsonrpc": "2.0", "method": "notifications/initialized" },
        { "jsonrpc": "2.0", "id": "batch-tools", "method": "tools/list" }
    ]))
    .await;
    let batch = mcp.recv().await;
    let batch = batch
        .as_array()
        .expect("batch must answer with a JSON array");
    assert_eq!(batch.len(), 2, "{batch:?}");
    assert_eq!(batch[0]["id"], "batch-ping");
    assert_eq!(batch[0]["result"], json!({}));
    assert_eq!(batch[1]["id"], "batch-tools");
    assert!(batch[1]["result"]["tools"].is_array());

    let list = mcp.request(json!(3), "tools/list", None).await;
    let tools = list["result"]["tools"].as_array().unwrap();
    let names: BTreeSet<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    let expected: BTreeSet<&str> = [
        "myrlet_list_tasks",
        "myrlet_show_task",
        "myrlet_submit_task",
        "myrlet_append_task",
        "myrlet_close_task",
        "myrlet_cancel_task",
        "myrlet_retry_task",
        "myrlet_chat_post",
        "myrlet_chat_list",
        "myrlet_list_messages",
        "myrlet_answer_message",
        "myrlet_show_doc",
        "myrlet_update_doc",
        "myrlet_watch_attention",
        "myrlet_stats",
        "myrlet_list_workers",
        "myrlet_list_roles",
        "myrlet_owner_brief",
        "myrlet_claim_task",
        "myrlet_report_progress",
        "myrlet_report_result",
        "myrlet_register_link",
        "myrlet_settle_task",
    ]
    .into_iter()
    .collect();
    assert_eq!(names, expected);
    for tool in tools {
        assert!(
            tool["description"]
                .as_str()
                .is_some_and(|text| !text.is_empty()),
            "missing description: {tool}"
        );
        assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        assert_eq!(tool["inputSchema"]["additionalProperties"], false, "{tool}");
        for key in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(
                tool["annotations"][key].is_boolean(),
                "{tool} is missing annotation {key}"
            );
        }
    }

    let unknown = mcp.call(json!(4), "myrlet_missing", json!({})).await;
    assert_eq!(unknown["error"]["code"], -32602, "{unknown}");
    assert!(unknown["error"]["message"]
        .as_str()
        .unwrap()
        .contains("myrlet_missing"));

    let invalid = mcp
        .call(json!(5), "myrlet_show_task", json!({ "bogus": true }))
        .await;
    let error = assert_tool_error(&invalid);
    assert!(
        error.contains("bogus") || error.contains("unknown field"),
        "{error}"
    );
    assert!(
        non_event_requests(&hub).is_empty(),
        "invalid arguments must not reach the Hub"
    );

    hub.missing_tasks
        .lock()
        .unwrap()
        .insert(TASK_ID.to_string());
    let missing = mcp
        .call(json!(6), "myrlet_show_task", json!({ "task_id": TASK_ID }))
        .await;
    let error = assert_tool_error(&missing);
    assert!(error.contains("404"), "{error}");
    assert!(error.contains("no such Task"), "{error}");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));

    mcp.send_raw("{not json\n").await;
    let parse_error = mcp.recv().await;
    assert_eq!(parse_error["error"]["code"], -32700, "{parse_error}");
    assert!(parse_error["id"].is_null());

    let pong = mcp.request(json!(7), "ping", None).await;
    assert_eq!(pong["id"], 7);

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
    assert!(stderr.contains("myrlet mcp:"), "{stderr}");
}

#[tokio::test]
async fn mcp_preserves_worker_credential_mode_without_admin_fallback() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = private_tempdir();
    let mut mcp = McpSession::start_with_env(
        &url,
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_HOME", home.path().to_str().unwrap()),
        ],
    )
    .await;
    let _ = mcp.initialize().await;
    let response = mcp
        .call(json!(2), "myrlet_show_task", json!({ "task_id": TASK_ID }))
        .await;
    let error = assert_tool_error(&response);
    assert!(error.contains("MYRLET_CREDENTIAL_MODE=worker"), "{error}");
    assert!(
        non_event_requests(&hub).is_empty(),
        "worker mode must not fall back to the Admin token"
    );
    let (status, _stderr) = mcp.finish().await;
    assert!(status.success());
}

#[tokio::test]
async fn mcp_tools_call_the_hub_client_with_existing_auth_and_core_surfaces() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;

    let submitted = mcp
        .call(
            json!(10),
            "myrlet_submit_task",
            json!({
                "title": "Review PR",
                "prompt": "Review the change.",
                "role": "reviewer",
                "handle": "review-42",
                "priority": "high",
                "depends_on": [DEPENDENCY_ID],
                "space_id": "ops",
                "capabilities": ["docker"],
                "preferred_executor_kind": "codex",
                "completion_policy": "manual",
                "idempotency_key": "submit-k1"
            }),
        )
        .await;
    let receipt = assert_tool_ok(&submitted);
    assert_eq!(receipt["id"], TASK_ID);
    assert_eq!(receipt["status"], "queued");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.method, "POST");
    assert_eq!(request.path, "/v1/tasks");
    assert_eq!(request.key.as_deref(), Some("submit-k1"));
    assert_eq!(request.authorization.as_deref(), Some("Bearer admin-token"));
    assert_eq!(request.body["role"], "reviewer");
    assert_eq!(request.body["handle"], "review-42");
    assert_eq!(request.body["priority"], "high");
    assert_eq!(request.body["spaceId"], "ops");
    assert_eq!(
        request.body["dependencies"],
        json!([{ "taskId": DEPENDENCY_ID, "condition": "finished" }])
    );
    assert_eq!(
        request.body["routing"]["requiredCapabilities"],
        json!(["docker"])
    );
    assert_eq!(request.body["routing"]["preferredExecutorKind"], "codex");
    assert_eq!(request.body["execution"]["completionPolicy"], "manual");
    assert!(
        request.body["execution"].get("preferredModel").is_none(),
        "omitted role-resolvable fields must stay absent: {}",
        request.body
    );

    let page = assert_tool_ok(
        &mcp.call(
            json!(11),
            "myrlet_list_tasks",
            json!({ "status": "running", "space_id": "ops", "limit": 5 }),
        )
        .await,
    );
    assert_eq!(page["totalTasks"], 1);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/tasks?status=running&spaceId=ops&limit=5");

    let show = assert_tool_ok(
        &mcp.call(json!(12), "myrlet_show_task", json!({ "task_id": TASK_ID }))
            .await,
    );
    assert_eq!(show["task"]["id"], TASK_ID);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, format!("/v1/tasks/{TASK_ID}"));

    let chat = assert_tool_ok(
        &mcp.call(
            json!(13),
            "myrlet_chat_post",
            json!({
                "space_id": "myrlet",
                "message": "@review-a ready",
                "from_task_id": TASK_ID,
                "idempotency_key": "chat-k1"
            }),
        )
        .await,
    );
    assert_eq!(chat["markdown"], "@review-a ready");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/spaces/myrlet/messages");
    assert_eq!(request.key.as_deref(), Some("chat-k1"));
    assert_eq!(request.body["fromTaskId"], TASK_ID);
    assert_eq!(request.body["markdown"], "@review-a ready");

    let chat_page = assert_tool_ok(
        &mcp.call(
            json!(14),
            "myrlet_chat_list",
            json!({ "space_id": "myrlet", "limit": 10 }),
        )
        .await,
    );
    assert_eq!(chat_page["messages"][0]["id"], MESSAGE_ID);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/spaces/myrlet/messages?limit=10");

    let board = assert_tool_ok(
        &mcp.call(
            json!(15),
            "myrlet_show_doc",
            json!({ "doc_id": "space:myrlet:board" }),
        )
        .await,
    );
    assert_eq!(board["id"], "space:myrlet:board");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/documents/space:myrlet:board");

    let updated = assert_tool_ok(
        &mcp.call(
            json!(16),
            "myrlet_update_doc",
            json!({
                "doc_id": "space:myrlet:board",
                "markdown": "# Board\n",
                "expected_revision": 2
            }),
        )
        .await,
    );
    assert_eq!(updated["revision"], 3);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.method, "PUT");
    assert_eq!(request.path, "/v1/documents/space:myrlet:board");
    assert_eq!(
        request.body,
        json!({ "markdown": "# Board\n", "expectedRevision": 2 })
    );

    let inbox = assert_tool_ok(
        &mcp.call(json!(17), "myrlet_list_messages", json!({ "limit": 5 }))
            .await,
    );
    assert!(inbox["messages"].is_array());
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/inbox?limit=5");

    let answered = assert_tool_ok(
        &mcp.call(
            json!(18),
            "myrlet_answer_message",
            json!({
                "message_id": MESSAGE_ID,
                "choice_id": "publish",
                "idempotency_key": "answer-k1"
            }),
        )
        .await,
    );
    assert_eq!(answered["answer"]["choiceId"], "publish");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, format!("/v1/inbox/{MESSAGE_ID}/answer"));
    assert_eq!(request.key.as_deref(), Some("answer-k1"));
    assert_eq!(request.body, json!({ "choiceId": "publish" }));

    let appended = assert_tool_ok(
        &mcp.call(
            json!(19),
            "myrlet_append_task",
            json!({
                "task_id": TASK_ID,
                "message": "also add the regression test",
                "request_id": "req_mcp_1",
                "after_round": 2
            }),
        )
        .await,
    );
    assert_eq!(appended["outcome"], "accepted");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, format!("/v1/tasks/{TASK_ID}/control"));
    assert_eq!(request.body["operation"], "append");
    assert_eq!(request.body["requestId"], "req_mcp_1");
    assert_eq!(request.body["afterRound"], 2);

    let closed = assert_tool_ok(
        &mcp.call(
            json!(20),
            "myrlet_close_task",
            json!({ "task_id": TASK_ID, "request_id": "req_close_1" }),
        )
        .await,
    );
    assert_eq!(closed["outcome"], "accepted");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.body["operation"], "close");
    assert_eq!(request.body["requestId"], "req_close_1");

    let cancelled = assert_tool_ok(
        &mcp.call(
            json!(21),
            "myrlet_cancel_task",
            json!({
                "task_id": TASK_ID,
                "reason": "stop",
                "idempotency_key": "cancel-k1"
            }),
        )
        .await,
    );
    assert_eq!(cancelled["status"], "cancelled");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, format!("/v1/tasks/{TASK_ID}/cancel"));
    assert_eq!(request.key.as_deref(), Some("cancel-k1"));
    assert_eq!(request.body, json!({ "reason": "stop" }));

    let retried = assert_tool_ok(
        &mcp.call(
            json!(22),
            "myrlet_retry_task",
            json!({ "task_id": TASK_ID, "idempotency_key": "retry-k1" }),
        )
        .await,
    );
    assert_eq!(retried["id"], TASK_ID);
    let retry_create = non_event_requests(&hub).pop().unwrap();
    assert_eq!(retry_create.method, "POST");
    assert_eq!(retry_create.path, "/v1/tasks");
    assert_eq!(retry_create.key.as_deref(), Some("retry-k1"));
    assert_eq!(retry_create.body["sourceTaskId"], TASK_ID);

    let attention = assert_tool_ok(
        &mcp.call(
            json!(23),
            "myrlet_watch_attention",
            json!({ "timeout_seconds": 1 }),
        )
        .await,
    );
    assert!(
        matches!(attention["outcome"].as_str(), Some("attention" | "timeout")),
        "{attention}"
    );

    let stats = assert_tool_ok(&mcp.call(json!(24), "myrlet_stats", json!({})).await);
    assert_eq!(stats["generatedAtMs"], 100);
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/stats");

    let workers = assert_tool_ok(&mcp.call(json!(25), "myrlet_list_workers", json!({})).await);
    assert_eq!(workers["workers"][0]["workerId"], "0000000000000000");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/workers");

    let roles = assert_tool_ok(&mcp.call(json!(26), "myrlet_list_roles", json!({})).await);
    assert_eq!(roles["roles"][0]["name"], "reviewer");
    let request = non_event_requests(&hub).pop().unwrap();
    assert_eq!(request.path, "/v1/roles");

    let brief = assert_tool_ok(&mcp.call(json!(29), "myrlet_owner_brief", json!({})).await);
    assert_eq!(brief["generatedAtMs"], 100);
    assert_eq!(brief["spaces"][0]["id"], "general");
    assert_eq!(brief["spaces"][0]["documents"]["memory"]["revision"], 2);
    assert_eq!(brief["recentOwnerMentions"][0]["mentions"][0], "owner");
    assert!(hub
        .all()
        .iter()
        .any(|request| request.path == "/v1/documents/space:general:memory"));

    let rejected_control = mcp
        .call(
            json!(27),
            "myrlet_append_task",
            json!({
                "task_id": TASK_ID,
                "message": "REJECT",
                "request_id": "req_reject_mcp"
            }),
        )
        .await;
    let error = assert_tool_error(&rejected_control);
    assert!(error.contains("\"outcome\":\"rejected\""), "{error}");

    let bad_args = mcp
        .call(
            json!(28),
            "myrlet_update_doc",
            json!({
                "doc_id": "space:myrlet:board",
                "markdown": "# Board\n",
                "expected_revision": -1
            }),
        )
        .await;
    let error = assert_tool_error(&bad_args);
    assert!(
        error.contains("expected_revision") || error.contains("invalid value"),
        "{error}"
    );

    mcp.send(&json!([
        {
            "jsonrpc": "2.0",
            "id": 40,
            "method": "tools/call",
            "params": { "name": "myrlet_stats", "arguments": {} }
        },
        { "jsonrpc": "2.0", "id": 41, "method": "ping" }
    ]))
    .await;
    let batch = mcp.recv().await;
    let batch = batch.as_array().expect("batch response");
    assert_eq!(batch.len(), 2, "{batch:?}");
    let stats_result =
        serde_json::from_str::<Value>(batch[0]["result"]["content"][0]["text"].as_str().unwrap())
            .unwrap();
    assert_eq!(stats_result["generatedAtMs"], 100);
    assert_eq!(batch[1]["id"], 41);

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_keeps_requests_responsive_during_long_watch_and_cancels_it() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;

    let started = Instant::now();
    mcp.send(&json!({
        "jsonrpc": "2.0",
        "id": 30,
        "method": "tools/call",
        "params": {
            "name": "myrlet_watch_attention",
            "arguments": { "timeout_seconds": 5 }
        }
    }))
    .await;

    let pong = tokio::time::timeout(Duration::from_secs(2), mcp.request(json!(31), "ping", None))
        .await
        .expect("ping must not wait for a long watch");
    assert_eq!(pong["id"], 31);

    let stats = tokio::time::timeout(
        Duration::from_secs(2),
        mcp.call(json!(32), "myrlet_stats", json!({})),
    )
    .await
    .expect("other tool calls must not wait for a long watch");
    let stats = assert_tool_ok(&stats);
    assert_eq!(stats["generatedAtMs"], 100);

    mcp.notify_with_params(
        "notifications/cancelled",
        json!({ "requestId": 30, "reason": "test cancellation" }),
    )
    .await;
    let cancelled = tokio::time::timeout(Duration::from_secs(2), mcp.recv())
        .await
        .expect("cancelled watch must return promptly");
    assert_eq!(cancelled["id"], 30, "{cancelled}");
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the 5s watch must have been cancelled"
    );

    let pong = mcp.request(json!(33), "ping", None).await;
    assert_eq!(pong["id"], 33);
    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_batch_cancellation_prevents_a_queued_write_from_reaching_the_hub() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;

    mcp.send(&json!([
        {
            "jsonrpc": "2.0",
            "id": 30,
            "method": "tools/call",
            "params": {
                "name": "myrlet_watch_attention",
                "arguments": { "timeout_seconds": 1 }
            }
        },
        {
            "jsonrpc": "2.0",
            "id": 31,
            "method": "tools/call",
            "params": {
                "name": "myrlet_cancel_task",
                "arguments": {
                    "task_id": TASK_ID,
                    "reason": "must not write",
                    "idempotency_key": "withdrawn-31"
                }
            }
        }
    ]))
    .await;
    mcp.notify_with_params(
        "notifications/cancelled",
        json!({ "requestId": 31, "reason": "withdraw queued call" }),
    )
    .await;

    let response = mcp.recv().await;
    let batch = response
        .as_array()
        .expect("cancelled batch call must keep one aggregate array response");
    assert_eq!(batch.len(), 2, "{batch:?}");
    let watcher = batch
        .iter()
        .find(|entry| entry["id"] == 30)
        .expect("id 30 response");
    assert!(
        watcher["result"]["content"][0]["text"].is_string(),
        "{watcher}"
    );
    let cancelled = batch
        .iter()
        .find(|entry| entry["id"] == 31)
        .expect("id 31 response");
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");
    assert!(
        non_event_requests(&hub)
            .iter()
            .all(|request| !request.path.ends_with("/cancel")),
        "the withdrawn cancel_task must perform zero Hub writes: {:?}",
        non_event_requests(&hub)
    );

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_batch_cancellation_cancels_an_active_standalone_watch() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;

    mcp.send(&json!({
        "jsonrpc": "2.0",
        "id": 40,
        "method": "tools/call",
        "params": {
            "name": "myrlet_watch_attention",
            "arguments": { "timeout_seconds": 5 }
        }
    }))
    .await;
    // The response to ping guarantees the watch request was admitted before the batch.
    let pong = mcp.request(json!(42), "ping", None).await;
    assert_eq!(pong["id"], 42);

    mcp.send(&json!([
        {
            "jsonrpc": "2.0",
            "method": "notifications/cancelled",
            "params": { "requestId": 40, "reason": "batch cancel" }
        },
        { "jsonrpc": "2.0", "id": 41, "method": "ping" }
    ]))
    .await;

    let deadline = Instant::now() + Duration::from_secs(2);
    let mut saw_cancel = false;
    let mut saw_batch = false;
    while !(saw_cancel && saw_batch) {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let frame = tokio::time::timeout(remaining, mcp.recv())
            .await
            .expect("batch cancellation must not wait for the watch timeout");
        if let Some(batch) = frame.as_array() {
            assert_eq!(batch.len(), 1, "{batch:?}");
            assert_eq!(batch[0]["id"], 41, "{batch:?}");
            assert_eq!(batch[0]["result"], json!({}), "{batch:?}");
            saw_batch = true;
        } else {
            assert_eq!(frame["id"], 40, "{frame}");
            assert_eq!(frame["error"]["code"], -32800, "{frame}");
            saw_cancel = true;
        }
    }

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_rejects_invalid_request_shapes_and_recovers_after_oversized_frame() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;

    for (label, id) in [
        ("null", Value::Null),
        ("fractional", json!(1.5)),
        ("boolean", json!(true)),
    ] {
        mcp.send(&json!({"jsonrpc": "2.0", "id": id, "method": "ping"}))
            .await;
        let response = mcp.recv().await;
        assert_eq!(response["error"]["code"], -32600, "{label}: {response}");
        assert!(response["id"].is_null(), "{label}: {response}");
    }
    for id in [json!("string-id"), json!(42)] {
        let pong = mcp.request(id.clone(), "ping", None).await;
        assert_eq!(pong["id"], id);
    }

    mcp.send(&json!({"jsonrpc": "1.0", "id": 7, "method": "ping"}))
        .await;
    let wrong_version = mcp.recv().await;
    assert_eq!(wrong_version["error"]["code"], -32600);
    assert_eq!(wrong_version["id"], 7);

    let unknown = mcp.request(json!(8), "unknown/method", None).await;
    assert_eq!(unknown["error"]["code"], -32601);

    let bad_initialize = mcp
        .request(json!(9), "initialize", Some(json!("not-an-object")))
        .await;
    assert_eq!(bad_initialize["error"]["code"], -32602);

    let bad_call = mcp
        .request(
            json!(10),
            "tools/call",
            Some(json!({"name": "myrlet_stats", "arguments": []})),
        )
        .await;
    assert_eq!(bad_call["error"]["code"], -32602);

    mcp.send(&json!([])).await;
    let empty_batch = mcp.recv().await;
    assert_eq!(empty_batch["error"]["code"], -32600);

    let padding = "x".repeat(protocol::MAX_REQUEST_BODY_BYTES);
    let oversized = format!(
        "{{\"jsonrpc\":\"2.0\",\"id\":11,\"method\":\"ping\",\"params\":{{\"pad\":\"{padding}\"}}}}\n"
    );
    mcp.send_raw(&oversized).await;
    let too_large = mcp.recv().await;
    assert_eq!(too_large["error"]["code"], -32600, "{too_large}");
    assert!(too_large["id"].is_null(), "{too_large}");
    assert!(
        too_large["error"]["message"]
            .as_str()
            .unwrap_or_default()
            .contains("2 MiB"),
        "{too_large}"
    );

    let pong = mcp.request(json!(12), "ping", None).await;
    assert_eq!(pong["id"], 12);
    assert!(
        non_event_requests(&hub).is_empty(),
        "rejected frames must not reach the Hub: {:?}",
        non_event_requests(&hub)
    );
    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_surfaces_an_uncertain_control_outcome_without_retrying() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;

    let response = mcp
        .call(
            json!(2),
            "myrlet_append_task",
            json!({"task_id": TASK_ID, "message": "UNCERTAIN"}),
        )
        .await;
    let error = assert_tool_error(&response);
    assert!(error.contains("\"outcome\":\"uncertain\""), "{error}");
    assert!(error.contains("\"reason\":\"replyTimeout\""), "{error}");
    let controls: Vec<_> = hub
        .all()
        .into_iter()
        .filter(|request| request.path.ends_with("/control"))
        .collect();
    assert_eq!(controls.len(), 1, "an uncertain reply must not be retried");
    assert_eq!(controls[0].body["operation"], "append");

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_worker_mode_uses_the_worker_credential_for_successful_calls() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let mut mcp = McpSession::start_with_env(
        &url,
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_HOME", home.path().to_str().unwrap()),
        ],
    )
    .await;
    let _ = mcp.initialize().await;

    let page = assert_tool_ok(&mcp.call(json!(2), "myrlet_list_tasks", json!({})).await);
    assert!(page["tasks"].is_array(), "{page}");
    let requests = non_event_requests(&hub);
    assert_eq!(requests.len(), 1, "{requests:?}");
    assert!(requests[0].path.starts_with("/v1/tasks"), "{requests:?}");
    assert_eq!(
        requests[0].authorization.as_deref(),
        Some("Bearer worker-bearer"),
        "worker mode must not fall back to the Admin token"
    );

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

fn high_signal_frame(name: &str, event_id: &str, seq: u64, epoch: &str) -> Value {
    let data = match name {
        "task.failed" => json!({
            "space_id": "general",
            "task_id": TASK_ID,
            "failed_at": "2026-12-21T08:55:50Z",
            "failure_category": "terminated"
        }),
        "task.finished" => json!({
            "space_id": "general",
            "task_id": TASK_ID,
            "finished_at": "2026-12-21T08:55:50Z"
        }),
        "inbox.attention_required" => json!({
            "message_id": MESSAGE_ID,
            "space_id": "general",
            "task_id": TASK_ID,
            "attention_kind": "decision_request"
        }),
        "chat.owner_mentioned" => json!({
            "message_id": MESSAGE_ID,
            "space_id": "general",
            "task_id": TASK_ID,
            "mentions": ["owner"]
        }),
        "worker.pending_approval" | "worker.offline" => json!({
            "worker_id": "0000000000000000"
        }),
        other => panic!("unexpected event {other}"),
    };
    json!({
        "kind": name,
        "createdAtMs": 1_797_843_350_303_i64,
        "payload": {
            "eventId": event_id,
            "name": name,
            "timestamp": "2026-12-21T08:55:50Z",
            "data": data,
            "cursor": null
        },
        "eventSeq": seq,
        "epochId": epoch
    })
}

#[tokio::test]
async fn mcp_emits_live_notification_messages_while_tool_calls_are_active() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    *hub.event_delay_ms.lock().unwrap() = Some(200);
    *hub.event_frames.lock().unwrap() = Some(vec![
        high_signal_frame("task.failed", "evt_failed_1", 1, "epoch-live"),
        high_signal_frame("task.finished", "evt_finished_2", 2, "epoch-live"),
        json!({
            "kind": "resyncRequired",
            "createdAtMs": 1_797_843_350_400_i64,
            "payload": {
                "resyncRequired": true,
                "reason": "evicted",
                "requestedAfterEvent": 0,
                "currentEventSeq": 3
            },
            "eventSeq": 3,
            "epochId": "epoch-live"
        }),
    ]);
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;

    mcp.send(&json!({
        "jsonrpc": "2.0",
        "id": 30,
        "method": "tools/call",
        "params": {
            "name": "myrlet_watch_attention",
            "arguments": { "timeout_seconds": 5 }
        }
    }))
    .await;
    mcp.send(&json!({ "jsonrpc": "2.0", "id": 31, "method": "ping" }))
        .await;

    let deadline = Instant::now() + Duration::from_secs(4);
    let mut notifications = Vec::new();
    let mut pong = None;
    while notifications.len() < 3 || pong.is_none() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        let frame = tokio::time::timeout(remaining, mcp.recv())
            .await
            .expect("live notifications must arrive while the watch is still running");
        if frame["method"] == "notifications/message" {
            notifications.push(frame);
        } else {
            assert_eq!(frame["id"], 31, "{frame}");
            assert_eq!(frame["result"], json!({}), "{frame}");
            pong = Some(frame);
        }
    }
    let failed = &notifications[0];
    assert_eq!(failed["jsonrpc"], "2.0");
    assert_eq!(failed["method"], "notifications/message");
    assert_eq!(failed["params"]["level"], "info");
    assert_eq!(failed["params"]["logger"], "myrlet");
    assert_eq!(failed["params"]["data"]["eventId"], "evt_failed_1");
    assert_eq!(failed["params"]["data"]["name"], "task.failed");
    assert_eq!(
        failed["params"]["data"]["timestamp"],
        "2026-12-21T08:55:50Z"
    );
    assert_eq!(failed["params"]["data"]["data"]["task_id"], TASK_ID);
    assert!(failed["params"]["data"].get("resyncRequired").is_none());

    let finished = &notifications[1];
    assert_eq!(finished["params"]["data"]["name"], "task.finished");
    assert_eq!(finished["params"]["data"]["eventId"], "evt_finished_2");

    let resync = &notifications[2];
    assert_eq!(resync["params"]["data"]["name"], "resyncRequired");
    assert_eq!(resync["params"]["data"]["resyncRequired"], true);
    assert_eq!(resync["params"]["data"]["data"]["reason"], "evicted");

    mcp.notify_with_params(
        "notifications/cancelled",
        json!({ "requestId": 30, "reason": "test finished" }),
    )
    .await;
    let cancelled = tokio::time::timeout(Duration::from_secs(2), mcp.recv())
        .await
        .expect("watch must still be cancellable");
    assert_eq!(cancelled["id"], 30, "{cancelled}");
    assert_eq!(cancelled["error"]["code"], -32800, "{cancelled}");

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_event_feed_reconnects_with_observed_after_event_and_epoch() {
    let hub = Hub::default();
    *hub.event_frames.lock().unwrap() = Some(vec![high_signal_frame(
        "task.failed",
        "evt_resume_7",
        7,
        "epoch-resume",
    )]);
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;

    let notification = mcp.recv().await;
    assert_eq!(notification["method"], "notifications/message");
    assert_eq!(notification["params"]["data"]["eventId"], "evt_resume_7");

    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let paths: Vec<String> = hub
            .all()
            .into_iter()
            .filter(|request| request.path.starts_with("/v1/events"))
            .map(|request| request.path)
            .collect();
        if paths
            .iter()
            .any(|path| path.contains("after_event=7") && path.contains("epoch=epoch-resume"))
        {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "event feed must reconnect with the observed cursor: {paths:?}"
        );
        tokio::time::sleep(Duration::from_millis(25)).await;
    }

    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
}

#[tokio::test]
async fn mcp_degrades_silently_for_worker_credentials_and_unavailable_streams() {
    // A Worker-tier credential receives 403 from /v1/events; tools must keep working and no
    // notification or error may leak to stdout/stderr.
    let hub = Hub::default();
    *hub.event_frames.lock().unwrap() = Some(vec![high_signal_frame(
        "inbox.attention_required",
        "evt_forbidden_1",
        1,
        "epoch-forbidden",
    )]);
    *hub.event_status.lock().unwrap() = Some(403);
    let url = start(hub.clone()).await;
    let home = short_worker_home("worker-bearer", &url);
    let mut mcp = McpSession::start_with_env(
        &url,
        &[
            ("MYRLET_CREDENTIAL_MODE", "worker"),
            ("MYRLET_HOME", home.path().to_str().unwrap()),
        ],
    )
    .await;
    let _ = mcp.initialize().await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let pong = mcp.request(json!(2), "ping", None).await;
    assert_eq!(pong["id"], 2);
    assert_eq!(pong["result"], json!({}));
    let page = assert_tool_ok(&mcp.call(json!(3), "myrlet_list_tasks", json!({})).await);
    assert!(page["tasks"].is_array(), "{page}");
    let event_request = hub
        .all()
        .into_iter()
        .find(|request| request.path == "/v1/events")
        .expect("the session attempted its global-read event subscription");
    assert_eq!(
        event_request.authorization.as_deref(),
        Some("Bearer worker-bearer")
    );
    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");

    // An Admin credential whose event stream answers 401 also degrades to tool-only mode.
    let hub = Hub::default();
    *hub.event_frames.lock().unwrap() = Some(vec![high_signal_frame(
        "task.finished",
        "evt_unauthorized_1",
        1,
        "epoch-unauthorized",
    )]);
    *hub.event_status.lock().unwrap() = Some(401);
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let _ = mcp.initialize().await;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let pong = mcp.request(json!(4), "ping", None).await;
    assert_eq!(pong["id"], 4);
    assert_eq!(pong["result"], json!({}));
    let (status, stderr) = mcp.finish().await;
    assert!(status.success(), "{stderr}");
    assert!(stderr.is_empty(), "{stderr}");
}

#[tokio::test]
async fn mcp_config_prints_json_and_toml_snippets_without_secrets_or_network() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let home = private_tempdir();
    save_admin(home.path(), &url, "adm_saved");
    let token = protocol::load_admin_credentials(&home.path().join("credentials.json"))
        .unwrap()
        .token;
    let home_text = home.path().to_str().unwrap();
    let env = [("MYRLET_HUB_URL", url.as_str()), ("MYRLET_HOME", home_text)];

    for args in [
        vec!["mcp", "config"],
        vec!["mcp", "config", "--client", "claude"],
        vec!["mcp", "config", "--client", "cursor"],
    ] {
        let (code, out, err) = run_with_env(&args, &env).await;
        assert_eq!(code, ExitCode::SUCCESS, "{args:?}: {err}");
        let snippet: Value = serde_json::from_str(&out).unwrap();
        let server = &snippet["mcpServers"]["myrlet"];
        assert_eq!(server["command"], "myrlet", "{args:?}: {out}");
        assert_eq!(server["args"], json!(["mcp"]), "{args:?}: {out}");
        assert_eq!(server["env"]["MYRLET_HUB_URL"], url, "{args:?}: {out}");
        assert_eq!(server["env"]["MYRLET_HOME"], home_text, "{args:?}: {out}");
        assert!(!out.contains(&token) && !err.contains(&token));
    }

    let (code, out, err) = run_with_env(&["mcp", "config", "--client", "codex"], &env).await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(out.contains("[mcp_servers.myrlet]"), "{out}");
    assert!(out.contains("command = \"myrlet\""), "{out}");
    assert!(out.contains("args = [\"mcp\"]"), "{out}");
    assert!(
        out.contains(&format!("MYRLET_HUB_URL = \"{url}\"")),
        "{out}"
    );
    assert!(
        out.contains(&format!("MYRLET_HOME = \"{home_text}\"")),
        "{out}"
    );
    assert!(!out.contains(&token) && !err.contains(&token));
    for client in ["claude", "cursor", "codex"] {
        let (_, raw, _) = run_with_env(&["mcp", "config", "--client", client], &env).await;
        let (code, json, err) =
            run_with_env(&["--json", "mcp", "config", "--client", client], &env).await;
        assert_eq!(code, ExitCode::SUCCESS, "{err}");
        assert_eq!(
            serde_json::from_str::<Value>(&json).unwrap(),
            json!({"snippet": raw})
        );
        assert!(!json.contains(&token) && !err.contains(&token));
    }
    assert!(
        hub.all().is_empty(),
        "mcp config must be read-only and offline"
    );

    let (code, _, err) = run_with_env(&["mcp", "config", "--client", "bogus"], &env).await;
    assert_eq!(code, ExitCode::from(2u8), "{err}");
    assert!(err.contains("--client"), "{err}");
}

#[tokio::test]
async fn mcp_config_uses_stored_hub_origin_and_default_operator_home() {
    let xdg = private_tempdir();
    let home = xdg.path().join("myrlet");
    protocol::ensure_private_dir(&home).unwrap();
    save_admin(&home, "https://hub.example", "adm_saved");
    let token = protocol::load_admin_credentials(&home.join("credentials.json"))
        .unwrap()
        .token;
    let home_text = home.to_str().unwrap();

    let (code, out, err) = run_with_env(
        &["mcp", "config", "--client", "codex"],
        &[("XDG_CONFIG_HOME", xdg.path().to_str().unwrap())],
    )
    .await;
    assert_eq!(code, ExitCode::SUCCESS, "{err}");
    assert!(
        out.contains("MYRLET_HUB_URL = \"https://hub.example\""),
        "{out}"
    );
    assert!(
        out.contains(&format!("MYRLET_HOME = \"{home_text}\"")),
        "{out}"
    );
    assert!(!out.contains(&token) && !err.contains(&token));
}

#[tokio::test]
async fn mcp_bounds_pending_calls_inside_batches_without_blocking_cancel_or_ping() {
    let hub = Hub::default();
    *hub.chat_messages.lock().unwrap() = Some(Vec::new());
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let count = protocol::MCP_MAX_BATCH_ITEMS;
    let calls: Vec<_> = (0..count)
        .map(|id| {
            json!({
                "jsonrpc":"2.0", "id":id, "method":"tools/call",
                "params":{"name":"myrlet_watch_attention", "arguments":{"timeout_seconds":30}}
            })
        })
        .collect();
    mcp.send(&Value::Array(calls)).await;
    let rejected = mcp
        .call(
            json!("excess"),
            "myrlet_cancel_task",
            json!({"task_id":TASK_ID}),
        )
        .await;
    assert_eq!(rejected["id"], "excess");
    assert_eq!(rejected["error"]["code"], protocol::MCP_LIMIT_ERROR_CODE);
    assert_eq!(mcp.request(json!("ping"), "ping", None).await["id"], "ping");
    let cancels: Vec<_> = (0..count)
        .map(|id| {
            json!({
                "jsonrpc":"2.0", "method":"notifications/cancelled", "params":{"requestId":id}
            })
        })
        .collect();
    mcp.send(&Value::Array(cancels)).await;
    let batch = mcp.recv().await;
    assert_eq!(batch.as_array().unwrap().len(), count);
    for id in 0..count {
        assert_eq!(batch[id]["id"], id);
        assert_eq!(batch[id]["error"]["code"], -32800);
    }
    assert_tool_ok(&mcp.call(json!("free"), "myrlet_stats", json!({})).await);
    assert!(!hub.all().iter().any(|r| r.path.ends_with("/cancel")));
    assert!(mcp.finish().await.0.success());
}

#[tokio::test]
async fn mcp_rejects_oversized_batches_before_writing_or_expanding_tools() {
    let hub = Hub::default();
    let url = start(hub.clone()).await;
    let mut mcp = McpSession::start(&url).await;
    let mut calls: Vec<_> = (0..protocol::MCP_MAX_BATCH_ITEMS)
        .map(|id| json!({"jsonrpc":"2.0", "id":id, "method":"tools/list"}))
        .collect();
    calls.push(json!({"jsonrpc":"2.0", "id":"write", "method":"tools/call",
        "params":{"name":"myrlet_cancel_task", "arguments":{"task_id":TASK_ID}}}));
    calls.push(json!({"jsonrpc":"2.0", "method":"notifications/initialized"}));
    mcp.send(&Value::Array(calls)).await;
    let batch = mcp.recv().await;
    let replies = batch.as_array().unwrap();
    assert_eq!(replies.len(), protocol::MCP_MAX_BATCH_ITEMS + 1);
    assert_eq!(replies.last().unwrap()["id"], "write");
    assert!(replies.iter().all(|r| r["error"]["code"] == -32600));
    assert!(hub.all().is_empty());
    assert!(mcp.finish().await.0.success());
}

#[tokio::test]
async fn mcp_cancellation_after_dispatch_preserves_the_single_write_receipt() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let (sent, mut writes) = tokio::sync::mpsc::channel(2);
    let app = Router::new().route(
        "/v1/tasks/:id/cancel",
        post(move || {
            let sent = sent.clone();
            async move {
                let (release, wait) = tokio::sync::oneshot::channel();
                sent.send(release).await.unwrap();
                wait.await.unwrap();
                Json(json!({"id":TASK_ID,"status":"cancelled","ownerWorkerId":"0000000000000000"}))
            }
        }),
    );
    let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let mut mcp = McpSession::start(&url).await;
    mcp.send(&json!({"jsonrpc":"2.0", "id":41, "method":"tools/call",
        "params":{"name":"myrlet_cancel_task", "arguments":{"task_id":TASK_ID,"reason":"stop", "idempotency_key":"committed-41"}}
    })).await;
    let release = tokio::time::timeout(Duration::from_secs(5), writes.recv())
        .await
        .unwrap()
        .unwrap();
    mcp.notify_with_params("notifications/cancelled", json!({"requestId":41}))
        .await;
    // A pong proves the server read the cancellation before the Hub sent its ACK.
    assert_eq!(mcp.request(json!(42), "ping", None).await["id"], 42);
    release.send(()).unwrap();
    let receipt = mcp.recv().await;
    assert_eq!(receipt["id"], 41);
    assert_eq!(assert_tool_ok(&receipt)["status"], "cancelled");
    assert!(mcp.finish().await.0.success()); // also checks for extra stdout frames
    assert!(writes.try_recv().is_err());
    server.abort();
}
