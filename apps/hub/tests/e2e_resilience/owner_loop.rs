//! An external Owner drives the real CLI, Hub and Worker through a Hub restart.
//! The Stream JSON fixture settles a turn per user message without provider access.

use std::time::Duration;

use crate::fixtures::{clear_trust_gates, show, show_status};
use crate::harness::{
    binaries, cli, enroll_and_pair, hub_url, online, poll, shutdown, spawn_daemon,
    start_hub_on_port, start_hub_retrying, write_script, SHARED_BOUNDARY,
};

const HARNESS: &str = r#"#!/bin/sh
turn=0
while IFS= read -r line; do
  case "$line" in
    *'"type":"user"'*)
      turn=$((turn + 1))
      printf '{"type":"assistant","message":{"content":[{"type":"text","text":"turn %d"}]}}\n' "$turn"
      printf '{"type":"result","subtype":"success","is_error":false,"result":"turn %d"}\n' "$turn"
      ;;
  esac
done
"#;

#[tokio::test]
async fn owner_continues_an_idle_manual_task_after_hub_restart() {
    let (hub, worker, myrlet) = binaries();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("home");
    protocol::ensure_private_dir(&home).unwrap();
    let (mut server, port) = start_hub_retrying(&hub, &home).await;
    let url = hub_url(port);
    let cli = cli(&myrlet, &home, &url);
    enroll_and_pair(&cli, &worker, &home, &url);
    let fixture = write_script(dir.path(), "manual.sh", HARNESS);
    let config = format!(
        "hub: '{url}'\nslots: 1\nexecutors:\n  - kind: claude\n    path: '{}'\n",
        fixture.display()
    );
    protocol::write_private_file_atomic(&home.join("worker/worker.yaml"), config.as_bytes())
        .unwrap();
    let mut daemon = spawn_daemon(
        &worker,
        &[("MYRLET_HOME", home.to_str().unwrap()), SHARED_BOUNDARY],
    );
    poll("online", Duration::from_secs(10), || online(&cli));
    clear_trust_gates(&cli);

    let draft = cli.run(&[
        "--json",
        "create",
        "task",
        "--title",
        "Review",
        "--prompt",
        "Review it",
    ]);
    let id = draft["id"].as_str().unwrap();
    cli.run(&["--json", "update", id, "--completion-policy", "manual"]);
    let trigger = ["--json", "trigger", id, "--idempotency-key", "release"];
    let receipt = cli.run(&trigger);
    assert_eq!(receipt["taskId"], id);
    assert!(receipt.get("nextDraftId").is_none());
    let listed = cli.run(&["--json", "list", "tasks"]);
    assert_eq!(listed["totalTasks"], 1);
    assert_eq!(listed["tasks"][0]["id"], id);
    let wait_idle = || {
        poll("idle status", Duration::from_secs(25), || {
            let detail = show(&cli, id);
            (show_status(&detail) == "idle").then_some(())
        });
    };
    wait_idle();
    shutdown(&mut server.0, "hub");
    let mut restarted = start_hub_on_port(&hub, &home, port).await;
    // A restart preserves the last confirmed lifecycle state; Idle is durable, not inferred
    // from a heartbeat sample.
    wait_idle();
    assert_eq!(cli.run(&trigger), receipt);

    let wait = cli.try_run(&["--json", "watch", id, "--timeout", "1"]);
    assert_eq!(wait.status.code(), Some(8));
    let decision: serde_json::Value = serde_json::from_slice(&wait.stdout).unwrap();
    assert_eq!(decision["outcome"], "timeout");
    assert_eq!(decision["remaining"], serde_json::json!([id]));
    let append = [
        "--json",
        "append",
        id,
        "--message",
        "Revise it",
        "--request-id",
        "revise",
    ];
    assert_eq!(cli.run(&append)["outcome"], "accepted");
    assert_eq!(cli.run(&append)["outcome"], "accepted");
    assert_eq!(cli.run(&["--json", "close", id])["outcome"], "accepted");
    let done = cli.run(&["--json", "watch", id, "--timeout", "20"]);
    assert_eq!(done["terminal"][0]["status"], "finished");
    let detail = show(&cli, id);
    // The ephemeral executionState field is gone: Idle is the durable status now.
    assert!(detail.get("executionState").is_none());
    assert!(detail["task"].get("executionState").is_none());
    // Each user message opened its own Round; the Round Result is the actual final output,
    // and there is no separate Summary deliverable.
    let rounds = crate::fixtures::rounds_page(&cli, id);
    let entries = rounds["rounds"].as_array().expect("round summaries");
    assert_eq!(entries.len(), 2, "one Round per submitted turn: {rounds}");
    assert_eq!(entries[0]["number"], 1);
    assert_eq!(entries[0]["reason"], "idle");
    assert_eq!(entries[1]["number"], 2);
    assert_eq!(entries[1]["hasResult"], true, "{rounds}");
    assert!(
        entries[1].get("summary").is_none(),
        "there is no separate Summary deliverable: {rounds}"
    );
    let second = crate::fixtures::round_detail(&cli, id, 2);
    assert_eq!(
        second["result"], "turn 2",
        "the Round Result is the settled final output: {second}"
    );
    assert!(detail["task"]["deliverable"].get("summary").is_none());
    shutdown(&mut daemon.0, "worker");
    shutdown(&mut restarted.0, "hub");
}
