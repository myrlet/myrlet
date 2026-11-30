//! Idempotency across a restart: the same `Idempotency-Key` with the same request replays
//! the Task committed to SQLite before the Hub restarted, while a different request under
//! that key is refused rather than silently replaying the old Task (`task-model.md`).

use std::process::{Command, Stdio};

use crate::harness::{binaries, ADMIN_TOKEN};
use crate::harness::{
    cli, hub_url, shutdown, start_hub_on_port, start_hub_retrying, write_hub_yaml, Cli,
};

/// Submit with one key; the parsed Task, or the Hub's status code and error code.
fn submit(cli: &Cli<'_>, key: &str, title: &str) -> Result<serde_json::Value, (u16, String)> {
    let output = Command::new(cli.bin)
        .args([
            "--json",
            "tasks",
            "submit",
            "--idempotency-key",
            key,
            "--title",
            title,
            "--prompt",
            "wait",
        ])
        .env("MYRLET_HOME", cli.home)
        .env("MYRLET_HUB_URL", cli.hub_url)
        .env("MYRLET_ADMIN_TOKEN", ADMIN_TOKEN)
        .stdin(Stdio::null())
        .output()
        .expect("run myrlet cli");
    if output.status.success() {
        return Ok(serde_json::from_slice(&output.stdout).expect("submit json"));
    }
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let status = stderr
        .split("Hub returned ")
        .nth(1)
        .and_then(|rest| rest.split_whitespace().next())
        .and_then(|code| code.parse().ok())
        .unwrap_or(0);
    let code = stderr
        .split('(')
        .nth(1)
        .and_then(|rest| rest.split(')').next())
        .unwrap_or("")
        .to_owned();
    Err((status, code))
}

fn task_count(cli: &Cli<'_>) -> usize {
    cli.run(&["--json", "tasks", "list"])["tasks"]
        .as_array()
        .map_or(0, Vec::len)
}

#[tokio::test]
async fn the_same_idempotency_key_replays_the_task_across_a_hub_restart() {
    let (hub_bin, _worker_bin, cli_bin) = binaries();
    let directory = tempfile::tempdir().expect("temp dir");
    let home = directory.path().join("home");
    myrlet_protocol::ensure_private_dir(&home).expect("create home");
    let (mut hub_guard, port) = start_hub_retrying(&hub_bin, &home).await;
    let url = hub_url(port);
    let client = cli(&cli_bin, &home, &url);

    let first = submit(&client, "restart-key", "First submission").expect("first submit");
    let first_id = first["id"].as_str().expect("first id").to_owned();
    assert_eq!(task_count(&client), 1);

    // Restart on the same port and data root; the idempotency record is durable.
    shutdown(&mut hub_guard.0, "hub");
    write_hub_yaml(&home, port);
    hub_guard = start_hub_on_port(&hub_bin, &home, port).await;
    // A restarted Hub has no live Worker; only the durable Task facts are asserted.

    let replay = submit(&client, "restart-key", "First submission").expect("replay submit");
    assert_eq!(
        replay["id"].as_str().expect("replay id"),
        first_id,
        "the replayed key returns the Task committed before the restart: {replay}"
    );
    assert_eq!(
        task_count(&client),
        1,
        "a replay never creates a second Task"
    );

    // The same key with a different request is a conflict, not a silent replay.
    let conflict = submit(&client, "restart-key", "Second submission");
    assert_eq!(
        conflict,
        Err((409, "IdempotencyConflict".to_owned())),
        "a reused key with a different request is refused"
    );
    assert_eq!(task_count(&client), 1);

    shutdown(&mut hub_guard.0, "hub");
}
