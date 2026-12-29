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

    async fn initialized(url: &str) -> Self {
        let mut session = Self::start(url).await;
        session.initialize().await;
        session
    }

    async fn worker(url: &str, home: &Path) -> Self {
        let mut session = Self::start_with_env(
            url,
            &[
                ("MYRLET_CREDENTIAL_MODE", "worker"),
                ("MYRLET_HOME", home.to_str().unwrap()),
            ],
        )
        .await;
        session.initialize().await;
        session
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

mod cancellation;
mod config;
mod credentials;
mod events;
mod handshake;
mod tools;
