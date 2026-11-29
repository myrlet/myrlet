//! A Hub with an open global SSE stream must still shut down on `SIGTERM`.
//!
//! The real `hub` binary is spawned so the production `shutdown_signal` path is exercised.
//! Every wait is bounded: a stream that ignores the drain, or a Hub that never exits, fails
//! the test instead of hanging the suite.

mod common;

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use common::{SseOutcome, SseStream, ADMIN};
use serde_json::json;

/// Drain bound the spawned Hub is configured with.
const SHUTDOWN_TIMEOUT_MS: u64 = 2_000;
/// Hard upper bound for one SSE read and for the process exit.
const SHUTDOWN_BOUND: Duration = Duration::from_secs(10);
/// Bound for the Hub to start answering `/v1/health`.
const STARTUP_BOUND: Duration = Duration::from_secs(10);

/// RAII wrapper so a panicking test never leaks the Hub process.
struct HubProcess(Child);

impl Drop for HubProcess {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Bind an ephemeral loopback port, then release it for the Hub to claim.
fn free_port() -> u16 {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind ephemeral port");
    listener.local_addr().expect("local addr").port()
}

/// Spawn the real Hub over `home` on `port` with a short drain bound.
///
/// The bind address and drain bound come from `hub/hub.yaml` alone; environment variables
/// never override it.
fn spawn_hub(home: &Path, port: u16) -> HubProcess {
    let hub_dir = home.join("hub");
    std::fs::create_dir_all(&hub_dir).expect("create hub dir");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hub_dir, std::fs::Permissions::from_mode(0o700))
            .expect("private hub dir");
    }
    let yaml = format!("bindAddr: 127.0.0.1:{port}\nshutdownTimeoutMs: {SHUTDOWN_TIMEOUT_MS}\n");
    let path = hub_dir.join("hub.yaml");
    std::fs::write(&path, yaml).expect("write hub.yaml");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
            .expect("private hub.yaml");
    }
    let child = Command::new(env!("CARGO_BIN_EXE_hub"))
        .env("MYRLET_HOME", home)
        .env("MYRLET_ADMIN_TOKEN", ADMIN)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn the hub binary");
    HubProcess(child)
}

/// Poll `/v1/health` until the Hub answers, failing inside `STARTUP_BOUND`.
async fn wait_until_healthy(base: &str) {
    let client = reqwest::Client::new();
    let deadline = tokio::time::Instant::now() + STARTUP_BOUND;
    loop {
        if let Ok(response) = client.get(format!("{base}/v1/health")).send().await {
            if response.status().is_success() {
                return;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the hub never became healthy at {base}/v1/health"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// Open the global SSE stream as Admin and assert it was authorized.
async fn open_stream(base: &str) -> SseStream {
    let response = reqwest::Client::new()
        .get(format!("{base}/v1/events"))
        .bearer_auth(ADMIN)
        .header("Accept", "text/event-stream")
        .send()
        .await
        .expect("open the global SSE stream");
    assert_eq!(response.status().as_u16(), 200, "SSE open rejected");
    SseStream::from_response(response)
}

/// Submit one Task as Admin, producing a committed global event.
async fn submit_task(base: &str) -> String {
    let definition = json!({ "title": "live", "prompt": "p" }).to_string();
    let response = reqwest::Client::new()
        .post(format!("{base}/v1/tasks"))
        .bearer_auth(ADMIN)
        .header("Idempotency-Key", "sse-shutdown")
        .body(definition)
        .send()
        .await
        .expect("submit a task");
    let status = response.status().as_u16();
    let body: serde_json::Value = response.json().await.expect("task body");
    assert_eq!(status, 201, "submit rejected: {body}");
    body["task"]["id"].as_str().expect("task id").to_owned()
}

/// Read until a frame names `task_id`, proving the stream is live rather than stalled.
async fn wait_for_task(stream: &mut SseStream, task_id: &str) {
    let deadline = tokio::time::Instant::now() + SHUTDOWN_BOUND;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match stream.next(remaining).await {
            Ok(Some(event)) if event["payload"]["taskId"] == task_id => return,
            Ok(Some(_)) => continue,
            Ok(None) => panic!("the stream ended before its first event"),
            Err(outcome) => panic!("{outcome:?} before the stream delivered an event"),
        }
    }
}

/// Read until the stream ends, failing on a timeout or a transport error.
async fn drain_until_end(stream: &mut SseStream) {
    let deadline = tokio::time::Instant::now() + SHUTDOWN_BOUND;
    loop {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        match stream.next(remaining).await {
            Ok(Some(_)) => continue,
            Ok(None) | Err(SseOutcome::Ended) => return,
            Err(outcome) => panic!("the stream must end with EOF, not {outcome:?}"),
        }
    }
}

/// Wait for the Hub process to exit, asserting a clean exit inside `SHUTDOWN_BOUND`.
async fn wait_for_exit(hub: &mut HubProcess) {
    let deadline = tokio::time::Instant::now() + SHUTDOWN_BOUND;
    loop {
        if let Some(exit) = hub.0.try_wait().expect("poll the hub process") {
            assert!(exit.success(), "the hub exited uncleanly: {exit}");
            return;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "the hub must exit within its shutdown bound"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// `SIGTERM` must end an open SSE stream and let the Hub exit within its own drain bound.
///
/// The stream is proven live by a delivered event before the signal is sent, so the test
/// cannot pass by observing a Hub that was merely unreachable or a stream that never
/// started. Before the fix the Hub kept waiting for the stream forever and both the stream
/// read and the process exit timed out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_ends_an_open_sse_stream() {
    let home = tempfile::tempdir().expect("temporary home");
    let port = free_port();
    let mut hub = spawn_hub(home.path(), port);
    let base = format!("http://127.0.0.1:{port}");
    wait_until_healthy(&base).await;

    let mut stream = open_stream(&base).await;
    let task_id = submit_task(&base).await;
    wait_for_task(&mut stream, &task_id).await;

    // SAFETY: kill takes a process ID and a signal; it does not dereference pointers.
    let signalled = unsafe { libc::kill(hub.0.id() as i32, libc::SIGTERM) };
    assert_eq!(signalled, 0, "send SIGTERM to the hub");

    drain_until_end(&mut stream).await;
    wait_for_exit(&mut hub).await;
}
