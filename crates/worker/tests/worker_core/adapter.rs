//! Adapter startup contract: the exact bootstrap prompt and the live Hub connection settings
//! a launched Harness inherits.

use std::path::{Path, PathBuf};
use std::time::Duration;

use myrlet_protocol::TaskId;
use myrlet_worker::ExecutorAdapter as _;
use myrlet_worker::{build_startup_prompt, ProcessAdapter};
use tokio::sync::mpsc;

use super::common::{submit_request, submit_request_with};

/// The exact bootstrap `harness-integration.md#startup-prompt` requires.
fn expected_bootstrap(task_id: &str) -> String {
    format!(
        "You are executing Myrlet Task {task_id}.\n\
Before starting any work, run:\n  \
myrlet context {task_id}\n\
Read the complete output. It contains the Hub, Space, Worker, and Task sections,\n\
including the Task's original prompt and how to report Progress, the Result,\n\
Deliverables, and completion. Then execute the Task accordingly.\n"
    )
}

#[test]
fn startup_prompt_is_the_exact_minimal_bootstrap() {
    let prompt = build_startup_prompt(&submit_request(Path::new("/tmp/task")));
    assert_eq!(prompt, expected_bootstrap("task_01"));
    assert!(prompt.ends_with('\n'));
    assert!(
        prompt.is_ascii(),
        "the bootstrap is fixed text plus the Task ID"
    );
    // The Task prompt and reporting instructions are never inlined.
    for absent in [
        "Progress file:",
        "Task prompt:",
        "Run the test suite.",
        "myrlet done task_01",
        "myrlet progress",
        "myrlet --json",
        "--json",
    ] {
        assert!(
            !prompt.contains(absent),
            "bootstrap must not contain {absent}"
        );
    }
    for forbidden in [
        "--mcp",
        "CLAUDE.md",
        ".mcp.json",
        "MYRLET_",
        "hook",
        "plugin",
    ] {
        assert!(!prompt.contains(forbidden), "must not inject {forbidden}");
    }
}

#[test]
fn startup_prompt_substitutes_the_task_id_byte_for_byte() {
    let prompt = build_startup_prompt(&submit_request_with(Path::new("/tmp/task"), "task_other"));
    assert_eq!(prompt, expected_bootstrap("task_other"));
    assert_eq!(prompt.matches("task_other").count(), 2);
}

#[test]
fn startup_prompt_names_an_authorized_previous_task_after_the_bootstrap() {
    let dir = Path::new("/var/lib/myrlet/worker/tasks/task_new");
    let mut req = submit_request_with(dir, "task_new");
    let plain = build_startup_prompt(&req);
    req.previous_task = Some(myrlet_worker::PreviousTask {
        task_id: TaskId::new("task_old"),
        task_dir: Some(PathBuf::from("/var/lib/myrlet/worker/tasks/task_old")),
    });
    let prompt = build_startup_prompt(&req);
    assert!(
        prompt.starts_with(&plain),
        "the continuation block follows the unchanged bootstrap: {prompt}"
    );
    assert!(prompt.contains("This Task continues earlier work from Myrlet Task task_old."));
    assert!(
        prompt.contains("Its previous working directory is /var/lib/myrlet/worker/tasks/task_old.")
    );
    assert!(prompt.contains(
        "This Task's ID and its `myrlet context` output supersede any earlier Session context."
    ));

    // A missing previous directory changes only the location sentence.
    req.previous_task = Some(myrlet_worker::PreviousTask {
        task_id: TaskId::new("task_gone"),
        task_dir: None,
    });
    let prompt = build_startup_prompt(&req);
    assert!(prompt.contains("This Task continues earlier work from Myrlet Task task_gone."));
    assert!(prompt.contains("Its previous working directory is no longer available."));
    assert!(!prompt.contains("Its previous working directory is /"));

    // No previous Task leaves the prompt byte-identical to the plain form.
    assert!(!plain.contains("This Task continues earlier work"));
    assert!(!plain.contains("supersede any earlier Session context"));
}

#[cfg(unix)]
#[tokio::test]
async fn launched_harness_inherits_live_hub_connection_settings() {
    let temp = tempfile::tempdir().unwrap();
    let ca = temp.path().join("hub-ca.pem");
    let adapter = ProcessAdapter::new(
        Some(PathBuf::from("/bin/sh")),
        vec![
            "-c".to_owned(),
            r#"printf '%s\n%s\n' "$MYRLET_HUB_URL" "$MYRLET_HUB_CA_FILE""#.to_owned(),
        ],
    );
    let mut request = submit_request(temp.path());
    request.hub_url = Some("https://hub.example.invalid:4140".to_owned());
    request.hub_ca_file = Some(ca.clone());
    let (on_exit, mut exited) = mpsc::channel(myrlet_worker::EXIT_CHANNEL_CAPACITY);
    adapter.submit(request, on_exit).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), exited.recv())
        .await
        .unwrap()
        .expect("end of handling");
    let output = std::fs::read_to_string(temp.path().join("events.jsonl")).unwrap();
    assert_eq!(
        output,
        format!("https://hub.example.invalid:4140\n{}\n", ca.display())
    );
}
