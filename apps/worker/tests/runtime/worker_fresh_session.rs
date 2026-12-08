//! Every claimed Task starts a fresh native Session in its own Task directory, even when
//! its definition links an earlier Task through `sourceTaskId`. No native Session store,
//! historical Session directory, or source Task directory is consulted before launch.

#![cfg(unix)]

use crate::support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::Duration;

use myrlet_protocol::{ExecutorKind, TaskId};
use myrlet_worker::TaskStore;
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::{eventually, temp_home, write_config, ClaimFixture, Report};
use tokio::sync::watch;

/// A fake Claude that records its argv and every stdin record, reports a Session named after
/// its Task directory, settles one turn, then exits when the Worker closes the control pipe.
fn write_fake_claude(path: &Path) {
    std::fs::write(
        path,
        "#!/bin/sh\n\
printf '%s\\n' \"$@\" > argv.json\n\
task=$(basename \"$PWD\")\n\
printf '{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"m\",\"session_id\":\"sess-%s\"}\\n' \"$task\"\n\
printf '{\"type\":\"result\",\"subtype\":\"success\",\"is_error\":false,\"result\":\"done\"}\\n'\n\
cat > stdin.log\n",
    )
    .expect("write fake claude");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

/// Wait for one more Hub report, naming the step so a stalled Worker fails where it happened.
async fn next_report(hub: &mut support::StubHub, step: &str) -> Report {
    tokio::time::timeout(Duration::from_secs(20), hub.next_report())
        .await
        .unwrap_or_else(|_| panic!("timed out waiting for {step}"))
}

/// Hint `task` until the Worker claims it. A wakeup is a stateless hint: the Worker may
/// decline one while a Slot is still being released, and the real Hub re-hints while the Task
/// stays queued. Model that instead of assuming the first hint is accepted.
async fn wait_for_claim(hub: &mut support::StubHub, task: &str) {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
    let mut reconnects = 0;
    loop {
        // The real Hub answers every reconnect with a fresh welcome. Without this the
        // Worker would wait for a welcome forever and could never claim again.
        if hub.welcome_reconnect().await {
            reconnects += 1;
        }
        hub.send_frame(support::wakeup_frame(task));
        let rehint = tokio::time::Instant::now() + Duration::from_millis(250);
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                panic!("timed out waiting for the claim for {task} ({reconnects} reconnect(s))");
            }
            let wait = rehint.min(deadline).saturating_duration_since(now);
            match tokio::time::timeout(wait, hub.next_report()).await {
                Ok(Report::Claim { task_id, .. }) if task_id == task => return,
                Ok(_) => {}
                Err(_) => break,
            }
        }
    }
}

/// Wait until the worker has finished handling `task` and released its Slot.
async fn wait_finished(hub: &mut support::StubHub, home: &myrlet_protocol::MyrletHome, task: &str) {
    loop {
        match next_report(hub, &format!("the Finish report for {task}")).await {
            Report::Finish { task_id, .. } if task_id == task => break,
            _ => continue,
        }
    }
    let task_id = TaskId::new(task);
    let tasks_dir = home.worker_tasks_dir();
    assert!(
        eventually(
            || TaskStore::open(tasks_dir.clone())
                .ok()
                .and_then(|store| store.get(&task_id))
                .is_some_and(|record| !record.occupies_slot()),
            Duration::from_secs(10),
        )
        .await,
        "{task} released its Slot"
    );
}

fn argv(task_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(task_dir.join("argv.json"))
        .expect("fake Harness argv")
        .lines()
        .map(str::to_owned)
        .collect()
}

fn stdin_records(task_dir: &Path) -> Vec<String> {
    std::fs::read_to_string(task_dir.join("stdin.log"))
        .expect("fake Harness stdin")
        .lines()
        .map(str::to_owned)
        .collect()
}

/// Task A then Task B with `sourceTaskId = A`: B links A but still launches a fresh native
/// Session and receives its bootstrap exactly once.
#[tokio::test(flavor = "multi_thread")]
async fn a_linked_task_still_starts_a_fresh_session_with_one_bootstrap() {
    let mut hub = support::start_with_claim_fixture(
        ExecutorKind::Claude,
        ClaimFixture {
            title: "Fresh session".to_owned(),
            task_prompt: "Work.".to_owned(),
            source_task_id: Some("task_a".to_owned()),
            ..ClaimFixture::default()
        },
    )
    .await;
    let (directory, home) = temp_home();
    let fake = directory.path().join("claude");
    write_fake_claude(&fake);
    // An unreadable directory in the Worker's home, shaped like a Harness Session store.
    // Nothing may consult it while launching a Task.
    let historical = home.worker_dir().join(".claude/projects/old-task");
    std::fs::create_dir_all(&historical).expect("historical Session directory");
    std::fs::write(historical.join("old.jsonl"), b"{}\n").expect("old Session file");
    std::fs::set_permissions(&historical, std::fs::Permissions::from_mode(0o000))
        .expect("make the historical Session directory unreadable");

    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    myrlet_worker_daemon::credentials::save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
    )
    .expect("credentials");
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    wait_for_claim(&mut hub, "task_a").await;
    wait_finished(&mut hub, &home, "task_a").await;

    wait_for_claim(&mut hub, "task_b").await;
    wait_finished(&mut hub, &home, "task_b").await;

    let a_dir = home.worker_tasks_dir().join("task_a");
    let b_dir = home.worker_tasks_dir().join("task_b");
    for dir in [&a_dir, &b_dir] {
        let args = argv(dir);
        assert!(
            !args.iter().any(|arg| arg == "--resume" || arg == "-r"),
            "a fresh native Session is never resumed: {args:?}"
        );
    }

    // B's definition still links A, but the launch carries no continuation text and no
    // Session preference: the bootstrap names B once and only B.
    let b_record = TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .get(&TaskId::new("task_b"))
        .expect("registered task B");
    assert_eq!(
        b_record
            .task_definition
            .as_ref()
            .and_then(|definition| definition.source_task_id.clone()),
        Some(TaskId::new("task_a")),
        "B links A through sourceTaskId"
    );
    let prompt = stdin_records(&b_dir).join("\n");
    assert_eq!(
        prompt
            .matches("You are executing Myrlet Task task_b.")
            .count(),
        1,
        "B receives its bootstrap exactly once: {prompt}"
    );
    assert!(
        !prompt.contains("continues earlier work from Myrlet Task"),
        "no Session-reuse continuation is injected: {prompt}"
    );
    assert!(
        !prompt.contains("task_a"),
        "B's bootstrap never names the linked Task: {prompt}"
    );

    support::stop_worker(worker, shutdown).await;
}
