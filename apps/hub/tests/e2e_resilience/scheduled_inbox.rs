//! Standalone Schedules and the immutable operator Inbox survive a Hub restart.
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::Value;

use crate::fixtures::{bare_yaml, show, show_status};
use crate::harness::{
    binaries, cli, enroll_and_pair, hub_url, online, poll, shutdown, spawn_daemon,
    start_hub_on_port, start_hub_retrying, worker_json, SHARED_BOUNDARY,
};

#[tokio::test]
async fn overdue_schedule_and_operator_marker_survive_restart() {
    let (hub, worker, myrlet) = binaries();
    let dir = tempfile::tempdir().unwrap();
    let home = dir.path().join("hub-home");
    let owner_home = dir.path().join("owner-home");
    protocol::ensure_private_dir(&home).unwrap();
    protocol::ensure_private_dir(&owner_home).unwrap();
    let (mut server, port) = start_hub_retrying(&hub, &home).await;
    let url = hub_url(port);
    let admin = cli(&myrlet, &home, &url);
    enroll_and_pair(&admin, &worker, &owner_home, &url);
    let worker_id = worker_json(&admin)["workerId"].as_str().unwrap().to_owned();
    let locator = format!("worker:{worker_id}");
    admin.run(&["--json", "update", &locator, "--permission-tier", "owner"]);
    let owner_run = |args: &[&str]| -> std::process::Output {
        Command::new(&myrlet)
            .arg("--json")
            .args(args)
            .env_remove("MYRLET_ADMIN_TOKEN")
            .env("MYRLET_HOME", &owner_home)
            .env("MYRLET_HUB_URL", &url)
            .stdin(Stdio::null())
            .output()
            .unwrap()
    };
    let owner = |args: &[&str]| -> Value {
        let output = owner_run(args);
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };

    // A standalone Schedule does not need a draft or a live Worker to own it.
    let template = dir.path().join("template.json");
    std::fs::write(&template, r#"{"title":"Audit","prompt":"Check changes"}"#).unwrap();
    let later = (protocol::now_ms() + 3_600_000).to_string();
    let schedule = owner(&[
        "create",
        "schedule",
        "--name",
        "Audit",
        "--file",
        template.to_str().unwrap(),
        "--next-trigger-at-ms",
        &later,
        "--repeat-every-seconds",
        "3600",
        "--idempotency-key",
        "schedule-1",
    ]);
    let schedule_id = schedule["id"].as_str().unwrap().to_owned();
    assert!(schedule["ownerWorkerId"].is_null());

    // The sending Worker must hold the claim on the originating Task. Start the paired
    // Worker briefly to claim and finish one Task, then stop it so the Schedule stays queued.
    admin.run(&["--json", "approve", &locator]);
    protocol::write_private_file_atomic(
        &owner_home.join("worker/worker.yaml"),
        bare_yaml(&url).as_bytes(),
    )
    .expect("write worker.yaml");
    let mut origin_worker = spawn_daemon(
        &worker,
        &[
            ("MYRLET_HOME", owner_home.to_str().unwrap()),
            SHARED_BOUNDARY,
        ],
    );
    poll("owner worker online", Duration::from_secs(10), || {
        online(&admin)
    });
    let submitted = admin.run(&[
        "--json",
        "submit",
        "--idempotency-key",
        "inbox-origin",
        "--title",
        "Inbox origin",
        "--prompt",
        "claim for inbox",
    ]);
    let origin_task = submitted["id"].as_str().unwrap().to_owned();
    poll("origin task finished", Duration::from_secs(15), || {
        (show_status(&show(&admin, &origin_task)) == "finished").then_some(())
    });
    shutdown(&mut origin_worker.0, "worker");

    // The Inbox is immutable: content is set at creation and only the Admin read marker changes.
    let message = owner(&[
        "create",
        "message",
        "--task-id",
        &origin_task,
        "--message",
        "Audit",
    ]);
    assert_eq!(message["senderWorkerId"], worker_id);
    assert_eq!(message["taskId"], origin_task);
    let target = format!("message:{}", message["id"].as_str().unwrap());
    let read = admin.run(&["--json", "update", &target, "--read"]);
    assert!(read["readAtMs"].is_number());
    assert!(read.get("updatedAtMs").is_none());
    let refused = owner_run(&["--json", "update", &target, "--message", "Audit queued"]);
    assert!(!refused.status.success());

    let at = protocol::now_ms() + 3000;
    owner(&[
        "update",
        &format!("schedule:{schedule_id}"),
        "--next-trigger-at-ms",
        &at.to_string(),
    ]);
    shutdown(&mut server.0, "hub");
    let downtime = (at - protocol::now_ms()).max(0) as u64;
    tokio::time::sleep(Duration::from_millis(downtime + 50)).await;
    let mut restarted = start_hub_on_port(&hub, &home, port).await;
    let task_id = poll("overdue schedule release", Duration::from_secs(10), || {
        let tasks = admin.run(&["--json", "list", "tasks"]);
        tasks["tasks"]
            .as_array()?
            .iter()
            .find(|task| task["title"] == "Audit" && task["status"] == "queued")
            .and_then(|task| task["id"].as_str())
            .map(str::to_owned)
    });
    let released = show(&admin, &task_id);
    assert!(released["task"]["ownerWorkerId"].is_null());
    let after = owner(&["list", "schedules"]);
    let schedules = after["schedules"].as_array().unwrap();
    assert_eq!(schedules.len(), 1);
    assert_eq!(schedules[0]["id"], schedule_id.as_str());
    assert_eq!(schedules[0]["nextTriggerAtMs"], at + 3_600_000);
    admin.run(&["--json", "cancel", &task_id]);
    assert_eq!(show_status(&show(&admin, &task_id)), "cancelled");

    // The operator read marker survives the restart and only Admin may change it.
    let unread = admin.run(&["--json", "update", &target, "--unread"]);
    assert!(unread["readAtMs"].is_null());
    assert_eq!(
        admin.run(&["--json", "list", "messages"])["messages"],
        serde_json::json!([unread])
    );
    shutdown(&mut restarted.0, "hub");
}
