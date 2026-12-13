//! The Owner and operator use separate credentials, including after a Hub restart.
use std::process::{Command, Stdio};
use std::time::Duration;

use serde_json::{json, Value};

use crate::fixtures::{show, show_status};
use crate::harness::{
    binaries, cli, enroll_and_pair, hub_url, poll, shutdown, start_hub_on_port, start_hub_retrying,
    worker_json,
};

#[tokio::test]
async fn overdue_draft_and_operator_marker_survive_restart() {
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
    let owner = |args: &[&str]| -> Value {
        let output = Command::new(&myrlet)
            .arg("--json")
            .args(args)
            .env_remove("MYRLET_ADMIN_TOKEN")
            .env("MYRLET_HOME", &owner_home)
            .env("MYRLET_HUB_URL", &url)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };

    // Pairing grants a durable identity. No live Worker is required to own a schedule.
    let later = (protocol::now_ms() + 3_600_000).to_string();
    let draft = owner(&[
        "create",
        "task",
        "--title",
        "Audit",
        "--prompt",
        "Check changes",
        "--repeat",
        "--trigger-at-ms",
        &later,
        "--repeat-every-seconds",
        "3600",
    ]);
    let id = draft["id"].as_str().unwrap();
    assert_eq!(draft["ownerWorkerId"], worker_id);
    let message = owner(&["create", "message", "--task-id", id, "--message", "Audit"]);
    assert_eq!(message["senderWorkerId"], worker_id);
    let target = format!("message:{}", message["id"].as_str().unwrap());
    let append = [
        "append",
        &target,
        "--message",
        " scheduled",
        "--idempotency-key",
        "notice",
    ];
    let appended = owner(&append);
    assert_eq!(appended["markdown"], "Audit scheduled");
    let read = admin.run(&["--json", "update", &target, "--read"]);
    assert!(read["readAtMs"].is_number());

    let at = protocol::now_ms() + 3000;
    owner(&["update", id, "--trigger-at-ms", &at.to_string()]);
    assert_eq!(show(&admin, id)["task"]["task"]["triggerAtMs"], at);
    shutdown(&mut server.0, "hub");
    let downtime = (at - protocol::now_ms()).max(0) as u64;
    tokio::time::sleep(Duration::from_millis(downtime + 50)).await;
    let mut restarted = start_hub_on_port(&hub, &home, port).await;
    poll("overdue draft release", Duration::from_secs(10), || {
        (show_status(&show(&admin, id)) == "queued").then_some(())
    });
    let page = owner(&["list", "tasks", "--status", "draft"]);
    let drafts = page["tasks"].as_array().unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0]["triggerAtMs"], at + 3_600_000);
    let next = drafts[0]["id"].as_str().unwrap();
    assert_ne!(next, id);
    owner(&["cancel", next]);
    assert_eq!(show_status(&show(&admin, next)), "cancelled");

    // Replaying a content change cannot undo a subsequent operator action.
    assert_eq!(owner(&append), appended);
    assert_eq!(admin.run(&["--json", "show", &target]), read);
    assert_eq!(
        owner(&["list", "messages", "--limit", "1"])["messages"],
        json!([read])
    );
    let edited = owner(&["update", &target, "--message", "Audit queued"]);
    assert_eq!(edited["markdown"], "Audit queued");
    assert!(edited["readAtMs"].is_null());
    admin.run(&["--json", "update", &target, "--read"]);
    let unread = admin.run(&["--json", "update", &target, "--unread"]);
    assert!(unread["readAtMs"].is_null());
    assert_eq!(
        admin.run(&["--json", "list", "messages"])["messages"],
        json!([unread])
    );
    shutdown(&mut restarted.0, "hub");
}
