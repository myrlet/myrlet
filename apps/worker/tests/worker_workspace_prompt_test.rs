//! Issue #96: claim-scoped prompt retrieval and truthful Activity `seq 0`.
//! Stand-ins record the actual final argv and stdin, so no paid model is invoked.

#![cfg(unix)]

pub mod support;

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use myrlet_protocol::inventory::ExecutorKind;
use myrlet_protocol::paths::{ensure_private_dir, write_private_file_atomic, MyrletHome};
use myrlet_protocol::LocalCommand;
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use serde_json::json;
use tokio::sync::watch;

use support::Report;

const TASK_ID: &str = "task_prompt_96";
const WORKSPACE_ID: &str = "workspace_96";
const WORKSPACE_PROMPT: &str = "WORKSPACE-CONTEXT-96: follow the shared workspace rules.";
const WORKER_PROMPT: &str = "WORKER-CONTEXT-96: use the homelab toolchain when running this Task.";
const TASK_PROMPT: &str =
    "\n  ORIGINAL-TASK-PROMPT-96: preserve this text byte for byte.\n\n\tKeep the trailing whitespace:   \n";

#[tokio::test(flavor = "multi_thread")]
async fn claude_receives_the_scoped_prompt_and_reports_it_as_seq_zero() {
    assert_scoped_prompt(ExecutorKind::Claude).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn codex_receives_the_scoped_prompt_and_reports_it_as_seq_zero() {
    assert_scoped_prompt(ExecutorKind::Codex).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn pi_receives_the_scoped_prompt_and_reports_it_as_seq_zero() {
    assert_scoped_prompt(ExecutorKind::Pi).await;
}

async fn assert_scoped_prompt(kind: ExecutorKind) {
    let mut hub = support::start_with_scoped_claim(
        kind,
        support::ScopedClaim {
            workspace_id: WORKSPACE_ID,
            workspace_prompt: WORKSPACE_PROMPT,
            task_prompt: TASK_PROMPT,
        },
    )
    .await;
    let dir = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(dir.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    let capture = dir.path().join("capture");
    std::fs::create_dir(&capture).expect("capture dir");
    let program = stand_in(dir.path(), &capture);
    let yaml = format!(
        "hub: {}\nprompt: {}\nslots: 1\nexecutors:\n  - kind: {}\n    path: {}\n",
        hub.url,
        serde_json::to_string(WORKER_PROMPT).expect("prompt json"),
        kind.as_str(),
        serde_json::to_string(&program.display().to_string()).expect("path json"),
    );
    write_private_file_atomic(&home.worker_config(), yaml.as_bytes()).expect("write config");

    let config = WorkerConfig::load(&home.worker_config()).expect("Worker configuration");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(
        hello["payload"]["inventory"]["executorKinds"],
        json!([kind.as_str()])
    );
    let reported = hello.to_string();
    assert!(
        !reported.contains(WORKER_PROMPT) && !reported.contains(WORKSPACE_PROMPT),
        "neither the local Worker prompt nor the Workspace prompt may enter inventory"
    );

    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        5_000,
        60_000,
    ));
    hub.send_frame(support::wakeup_frame(TASK_ID));

    let capture_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    while !capture.join("prompt").exists() {
        assert!(
            tokio::time::Instant::now() < capture_deadline,
            "{} never received its startup prompt",
            kind.as_str()
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let context = myrlet_protocol::send(
        &home.worker_control_socket(),
        &LocalCommand::ContextShow {
            task_id: TASK_ID.into(),
        },
    )
    .expect("control socket reachable");
    assert!(context.local_receipt);
    let context = context.context.expect("claim-captured prompt context");
    assert_eq!(context.workspace_id.as_str(), WORKSPACE_ID);
    assert_eq!(context.workspace_prompt.as_deref(), Some(WORKSPACE_PROMPT));
    assert_eq!(context.worker_prompt.as_deref(), Some(WORKER_PROMPT));

    // Finish follows the final Activity flush, so this captures seq 0.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(30);
    let mut seq_zero = None;
    loop {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the Worker never reached Finish"
        );
        match hub.next_report().await {
            Report::Activity { task_id, items, .. } if task_id == TASK_ID => {
                seq_zero = items
                    .into_iter()
                    .find(|item| item.seq == 0)
                    .and_then(|item| item.text)
                    .or(seq_zero);
            }
            Report::Finish { task_id, .. } if task_id == TASK_ID => break,
            _ => {}
        }
    }

    // The stand-in records what the adapter actually launched; stdin must stay empty.
    let captured = std::fs::read_to_string(capture.join("prompt")).expect("captured final argv");
    assert!(
        std::fs::read(capture.join("stdin"))
            .expect("captured stdin")
            .is_empty(),
        "{} must receive the startup prompt on argv with stdin at /dev/null",
        kind.as_str()
    );
    assert_startup_prompt(&captured);
    assert_eq!(
        seq_zero.as_deref(),
        Some(captured.as_str()),
        "Activity seq 0 must be byte-identical to the prompt {} received",
        kind.as_str()
    );

    support::stop_worker(worker, shutdown).await;
}

/// Executable stand-in that records the final argv element and drains stdin.
fn stand_in(dir: &Path, capture: &Path) -> PathBuf {
    let path = dir.join("stand-in");
    let capture = capture.display().to_string().replace('\'', "'\\''");
    let script = format!(
        "#!/bin/sh\ncat > '{capture}/stdin'\nfor arg in \"$@\"; do last=\"$arg\"; done\nprintf '%s' \"$last\" > '{capture}/prompt'\nsleep 1\n"
    );
    std::fs::write(&path, script).expect("write stand-in");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
    path
}

fn assert_startup_prompt(prompt: &str) {
    let at = |text: &str| {
        prompt
            .find(text)
            .unwrap_or_else(|| panic!("missing prompt section {text:?}:\n{prompt}"))
    };
    let operational = at("You may report Progress.");
    let done = at(&format!("myrlet done {TASK_ID}"));
    let context = at(&format!("myrlet --json context show {TASK_ID}"));
    let task = at("ORIGINAL-TASK-PROMPT-96");

    assert!(
        operational < done && done < context && context < task,
        "operational instructions, context read command, then the Task prompt:\n{prompt}"
    );
    assert!(!prompt.contains(WORKSPACE_PROMPT));
    assert!(!prompt.contains(WORKER_PROMPT));
    assert!(
        prompt.ends_with(TASK_PROMPT),
        "the original Task prompt must be preserved verbatim, including whitespace:\n{prompt:?}"
    );
}
