//! Live Claude Activity: a synthetic Stream JSON fixture emits non-redacted thinking while its
//! Task is still dispatched. The Hub must return that text through the normal Activity read and
//! must not expose signatures, encrypted blocks, or an archive before handling ends.

use std::time::Duration;

use serde_json::json;

use crate::fixtures::{clear_trust_gates, show, show_status, submit_task};
use crate::harness::{
    binaries, cli, enroll_and_pair, poll, register_capability, run_worker, spawn_daemon, start_hub,
    write_script, ADMIN_TOKEN, SHARED_BOUNDARY,
};

const THINKING_SENTINEL: &str = "LIVE-THINKING-SENTINEL-236";
const SUMMARY_SENTINEL: &str = "SYNTHETIC-PROVIDER-SUMMARY-236";
const SECOND_SENTINEL: &str = "SECOND-THINKING-SENTINEL-236";

/// Synthetic Claude Stream JSON. It emits two non-redacted thinking blocks plus one encrypted
/// redacted block, then keeps the turn active until the Worker sends a control request.
const LIVE_CLAUDE: &str = r#"#!/bin/sh
emit() { printf '%s\n' "$1"; }
active=0
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      emit '{"type":"system","subtype":"init","session_id":"synthetic-live-session","model":"synthetic-model"}'
      emit '{"type":"assistant","message":{"content":[{"type":"thinking","thinking":"LIVE-THINKING-SENTINEL-236","signature":"SIGNATURE-SENTINEL-236","summary":"SYNTHETIC-PROVIDER-SUMMARY-236"},{"type":"redacted_thinking","data":"ENCRYPTED-SENTINEL-236","signature":"REDACTED-SIGNATURE-SENTINEL-236"},{"type":"thinking","thinking":"SECOND-THINKING-SENTINEL-236"}]},"uuid":"synthetic-live-block","session_id":"synthetic-live-session"}'
      active=1
      ;;
  esac
  case "$line" in
    *control_request*)
      if [ "$active" -eq 1 ]; then
        id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
        emit "{\"type\":\"control_response\",\"response\":{\"subtype\":\"success\",\"request_id\":\"$id\",\"response\":{}}}"
        emit '{"type":"result","subtype":"error_during_execution","is_error":true,"result":null,"session_id":"synthetic-live-session","usage":{"input_tokens":0,"output_tokens":0,"cache_read_input_tokens":0,"cache_creation_input_tokens":0}}'
        active=0
      fi
      ;;
  esac
done
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn live_claude_thinking_reaches_activity_before_finish_and_archive() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let cli = cli(&cli_bin, &home, &hub_url);
    register_capability(&cli, "shell");
    enroll_and_pair(&cli, &worker_bin, &home, &hub_url);

    let harness = write_script(directory.path(), "live-claude-thinking.sh", LIVE_CLAUDE);
    let worker_yaml = format!(
        "hub: '{hub_url}'\nslots: 1\ncapabilities: [shell]\nexecutors:\n  - kind: claude\n    path: '{}'\n",
        harness.display()
    );
    myrlet_protocol::write_private_file_atomic(
        &home.join("worker/worker.yaml"),
        worker_yaml.as_bytes(),
    )
    .expect("write worker.yaml");
    run_worker(&worker_bin, &home, &["check-config"]);

    let mut worker_guard = spawn_daemon(
        &worker_bin,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll("the worker to come online", Duration::from_secs(10), || {
        let listed = cli.run(&["--json", "list", "workers"]);
        (listed["workers"][0]["online"] == json!(true)).then_some(())
    });
    clear_trust_gates(&cli);

    let task = submit_task(
        &cli,
        "live-claude-thinking",
        "Live Claude thinking",
        "THINK-WAIT synthetic fixture",
        "shell",
        Some(30),
    );
    let items = poll(
        "Claude thinking text to reach the live Hub Activity",
        Duration::from_secs(20),
        || {
            let page = cli.run(&["--json", "activity", &task, "--limit", "200"]);
            let items = page["items"].as_array()?.clone();
            items
                .iter()
                .any(|item| {
                    item["kind"] == "reasoning" && item["data"]["text"] == THINKING_SENTINEL
                })
                .then_some(items)
        },
    );

    // The sentinel is visible while the Task is still handling, before Finish or any archive.
    let shown = show(&cli, &task);
    assert_eq!(show_status(&shown), "dispatched", "task: {}", shown["task"]);
    assert!(shown["task"]["deliverable"]["result"].is_null());
    let archive = reqwest::Client::new()
        .get(format!("{hub_url}/v1/tasks/{task}/archive"))
        .bearer_auth(ADMIN_TOKEN)
        .send()
        .await
        .expect("read archive");
    assert_eq!(
        archive.status(),
        reqwest::StatusCode::NOT_FOUND,
        "an unfinished Task has no confirmed archive"
    );

    let reasoning: Vec<_> = items
        .iter()
        .filter(|item| item["kind"] == "reasoning")
        .collect();
    assert_eq!(reasoning.len(), 2, "two non-redacted blocks: {items:?}");
    assert_eq!(reasoning[0]["data"]["text"], THINKING_SENTINEL);
    assert_eq!(reasoning[0]["data"]["displaySummary"], SUMMARY_SENTINEL);
    assert_eq!(reasoning[1]["data"]["text"], SECOND_SENTINEL);
    assert!(reasoning[1]["data"].get("displaySummary").is_none());
    assert_eq!(
        shown["task"]["activityCount"].as_u64(),
        Some(items.len() as u64)
    );

    let serialized = serde_json::to_string(&items).expect("serialize Activity");
    assert!(serialized.contains(THINKING_SENTINEL));
    assert!(serialized.contains(SUMMARY_SENTINEL));
    assert!(serialized.contains(SECOND_SENTINEL));
    for hidden in [
        "SIGNATURE-SENTINEL-236",
        "ENCRYPTED-SENTINEL-236",
        "REDACTED-SIGNATURE-SENTINEL-236",
    ] {
        assert!(
            !serialized.contains(hidden),
            "hidden payload leaked: {hidden}"
        );
    }
    assert!(!items
        .iter()
        .any(|item| item["kind"] == "unknown" && item["sourceType"] == "assistant"));

    // Stop the synthetic live turn only after every live-read assertion above.
    let cancelled = cli.run(&[
        "--json",
        "cancel",
        &task,
        "--reason",
        "synthetic live fixture complete",
    ]);
    assert_eq!(cancelled["status"], "cancelled", "cancel: {cancelled}");

    hub_guard.0.kill().ok();
    worker_guard.0.kill().ok();
}
