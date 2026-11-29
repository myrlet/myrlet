//! Permission tiers across the real binaries: a `worker`-tier credential is denied global
//! reads, an `owner`-tier credential is allowed them, and the Admin token is never accepted
//! as a Worker principal (`authorization.md`).

use std::process::{Command, Stdio};
use std::time::Duration;

use crate::fixtures::clear_trust_gates;
use crate::harness::{
    binaries, cli, enroll_and_pair, online_epoch, poll, shutdown, spawn_daemon, start_hub,
    ADMIN_TOKEN,
};

/// Run the real CLI as a Worker/Owner principal: `MYRLET_HOME` only, never an Admin token.
fn run_without_admin(
    cli_bin: &std::path::Path,
    home: &std::path::Path,
    hub_url: &str,
    args: &[&str],
) -> (bool, String, String) {
    let output = Command::new(cli_bin)
        .args(args)
        .env("MYRLET_HOME", home)
        .env("MYRLET_HUB_URL", hub_url)
        .env_remove("MYRLET_ADMIN_TOKEN")
        .stdin(Stdio::null())
        .output()
        .expect("run myrlet cli");
    (
        output.status.success(),
        String::from_utf8_lossy(&output.stdout).into_owned(),
        String::from_utf8_lossy(&output.stderr).into_owned(),
    )
}

#[tokio::test]
async fn worker_tier_is_denied_global_reads_and_owner_is_allowed() {
    let (hub_bin, worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;
    let admin = cli(&cli_bin, &home, &hub_url);
    let env_home = home.to_str().expect("utf-8 home");

    enroll_and_pair(&admin, &worker_bin, &home, &hub_url);
    std::fs::write(
        home.join("worker/worker.yaml"),
        format!("hubUrl: '{hub_url}'\nslots: []\n"),
    )
    .expect("write worker.yaml");
    let mut worker_guard = spawn_daemon(&worker_bin, &[("MYRLET_HOME", env_home)]);
    poll("worker online", Duration::from_secs(10), || {
        online_epoch(&admin)
    });
    clear_trust_gates(&admin);

    // A newly paired Worker is `worker` tier: global reads are refused at the Hub.
    let (ok, _, stderr) =
        run_without_admin(&cli_bin, &home, &hub_url, &["--json", "tasks", "list"]);
    assert!(!ok, "worker-tier global read must fail");
    assert!(
        stderr.contains("403") && stderr.contains("Forbidden"),
        "worker-tier denial names 403 Forbidden: {stderr}"
    );

    let (ok, _, stderr) =
        run_without_admin(&cli_bin, &home, &hub_url, &["--json", "workers", "list"]);
    assert!(!ok, "worker-tier fleet read must fail");
    assert!(
        stderr.contains("403") && stderr.contains("Forbidden"),
        "worker-tier fleet denial names 403 Forbidden: {stderr}"
    );

    // Admin promotes the Worker to `owner`; the same credential now reads globally.
    let worker_id = admin.run(&["--json", "workers", "list"])["workers"][0]["workerId"]
        .as_str()
        .expect("worker id")
        .to_owned();
    admin.run(&[
        "--json",
        "workers",
        "permission",
        "set",
        &worker_id,
        "--tier",
        "owner",
    ]);

    let (ok, stdout, stderr) =
        run_without_admin(&cli_bin, &home, &hub_url, &["--json", "tasks", "list"]);
    assert!(ok, "owner-tier global read must succeed: {stderr}");
    let page: serde_json::Value = serde_json::from_str(&stdout).expect("tasks list json");
    assert!(
        page["tasks"].is_array(),
        "owner-tier list exposes tasks: {page}"
    );

    shutdown(&mut worker_guard.0, "worker");
    shutdown(&mut hub_guard.0, "hub");
}

#[tokio::test]
async fn admin_token_is_never_accepted_as_a_worker_claim() {
    let (hub_bin, _worker_bin, _cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, hub_url) = start_hub(&hub_bin, &home).await;

    let response = reqwest::Client::new()
        .post(format!("{hub_url}/v1/workers/claim"))
        .bearer_auth(ADMIN_TOKEN)
        .json(&serde_json::json!({
            "taskId": "task_admin_claim",
            "slotId": "slot-a",
            "connectionEpoch": 1,
        }))
        .send()
        .await
        .expect("post claim");
    assert_eq!(
        response.status().as_u16(),
        401,
        "the Admin principal cannot impersonate a Worker claim"
    );

    shutdown(&mut hub_guard.0, "hub");
}
