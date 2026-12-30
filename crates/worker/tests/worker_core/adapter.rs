//! Adapter startup contract: the exact bootstrap prompt and the live Hub connection settings
//! a launched Harness inherits.

use std::path::PathBuf;
use std::time::Duration;

use execution::ExecutorAdapter as _;
use execution::{build_startup_prompt, ProcessAdapter};
use protocol::TaskId;
use tokio::sync::mpsc;

use super::common::submit_request;

#[test]
fn startup_prompt_requests_execution_in_the_same_turn_as_context() {
    let prompt = build_startup_prompt(&TaskId::new("R1DX502S605EFK24").unwrap());
    assert_eq!(
        prompt,
        "Run myrlet context R1DX502S605EFK24.\n\
         Follow the returned instructions and execute the assigned Task in this turn.\n"
    );
}

#[test]
fn startup_prompt_keeps_task_details_and_reporting_out_of_the_bootstrap() {
    let prompt = build_startup_prompt(&TaskId::new("R1DX502S605EFK24").unwrap());
    assert!(
        prompt.is_ascii(),
        "the bootstrap is fixed text plus the Task ID"
    );
    // The Task prompt and reporting instructions are never inlined.
    for absent in [
        "Progress file:",
        "Task prompt:",
        "Run the test suite.",
        "myrlet done R1DX502S605EFK24",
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
    let prompt = build_startup_prompt(&TaskId::new("CCCC000000000001").unwrap());
    // Process executors read the Task ID from the first line.
    assert_eq!(
        prompt.lines().next(),
        Some("Run myrlet context CCCC000000000001.")
    );
    assert_eq!(prompt.matches("CCCC000000000001").count(), 1);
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
            r#"printf '%s\n%s\n%s\n%s\n' "$MYRLET_HUB_URL" "$MYRLET_HUB_CA_FILE" "$MYRLET_CREDENTIAL_MODE" "${MYRLET_ADMIN_TOKEN-unset}""#.to_owned(),
        ],
    );
    let mut request = submit_request(temp.path());
    request.hub_url = Some("https://hub.example.invalid:4140".to_owned());
    request.hub_ca_file = Some(ca.clone());
    let (on_exit, mut exited) = mpsc::channel(execution::EXIT_CHANNEL_CAPACITY);
    adapter.submit(request, on_exit).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), exited.recv())
        .await
        .unwrap()
        .expect("end of handling");
    let output = std::fs::read_to_string(temp.path().join("events.jsonl")).unwrap();
    assert_eq!(
        output,
        format!(
            "https://hub.example.invalid:4140\n{}\nworker\nunset\n",
            ca.display()
        )
    );
}
