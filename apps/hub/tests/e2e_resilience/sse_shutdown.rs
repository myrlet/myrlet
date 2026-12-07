//! A Hub with an open global SSE stream must still shut down on `SIGTERM`.
//!
//! The real `hub` binary is spawned so the production `shutdown_signal` path is exercised.
//! Every wait is bounded: a stream that ignores the drain, or a Hub that never exits, fails
//! the test instead of hanging the suite. The process and SSE helpers are shared.

use std::time::Duration;

use serde_json::json;

use super::hub_common::{SseOutcome, SseStream};
use crate::harness::{
    binaries, free_port, hub_url, spawn_daemon, terminate, wait_clean_exit, wait_healthy,
    write_hub_yaml_with, ADMIN_TOKEN,
};

/// Drain bound the spawned Hub is configured with.
const SHUTDOWN_TIMEOUT_MS: u64 = 2_000;
/// Hard upper bound for one SSE read and for the process exit.
const SHUTDOWN_BOUND: Duration = Duration::from_secs(10);

/// Open the global SSE stream as Admin and assert it was authorized.
async fn open_stream(base: &str) -> SseStream {
    let response = reqwest::Client::new()
        .get(format!("{base}/v1/events"))
        .bearer_auth(ADMIN_TOKEN)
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
        .bearer_auth(ADMIN_TOKEN)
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

/// `SIGTERM` must end an open SSE stream and let the Hub exit within its own drain bound.
///
/// The stream is proven live by a delivered event before the signal is sent, so the test
/// cannot pass by observing a Hub that was merely unreachable or a stream that never
/// started.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shutdown_ends_an_open_sse_stream() {
    let (hub_bin, _, _) = binaries();
    let directory = tempfile::tempdir().expect("temporary home");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let port = free_port();
    write_hub_yaml_with(
        &home,
        port,
        &format!("shutdownTimeoutMs: {SHUTDOWN_TIMEOUT_MS}\n"),
    );
    // Provision one ordinary Admin CLI credential before the Hub opens its database.
    crate::harness::prepare_seeded_home(&home, &hub_url(port));
    let mut hub = spawn_daemon(
        &hub_bin,
        &[("MYRLET_HOME", home.to_str().expect("utf-8 home"))],
    );
    let base = hub_url(port);
    wait_healthy(&base).await;

    let mut stream = open_stream(&base).await;
    let task_id = submit_task(&base).await;
    wait_for_task(&mut stream, &task_id).await;

    terminate(&hub.0);
    drain_until_end(&mut stream).await;
    wait_clean_exit(&mut hub.0, "the hub", SHUTDOWN_BOUND);
}
