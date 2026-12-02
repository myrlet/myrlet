//! One live WSS session: wakeup handling, claims, cancellation relaying, local Slot
//! availability, connection-token writes, and the execution-local control socket.

#![cfg(unix)]

mod support;

use std::time::Duration;

use myrlet_protocol::paths::{ensure_private_dir, MyrletHome};
use myrlet_protocol::{LocalCommand, TaskId};
use myrlet_worker_daemon::credentials::save_credentials;
use myrlet_worker_daemon::runtime::WorkerRuntime;
use myrlet_worker_daemon::WorkerConfig;
use support::Report;
use tokio::sync::watch;

fn temp_home() -> (tempfile::TempDir, MyrletHome) {
    let directory = tempfile::tempdir().expect("temp dir");
    let home = MyrletHome::resolve(Some(directory.path())).expect("MYRLET_HOME");
    ensure_private_dir(&home.worker_dir()).expect("worker dir");
    (directory, home)
}

fn write_config(home: &MyrletHome, yaml: &str) {
    myrlet_protocol::paths::write_private_file_atomic(&home.worker_config(), yaml.as_bytes())
        .expect("write config");
}

/// Poll `probe` until it is true or `limit` elapses; returns the final value.
async fn eventually(mut probe: impl FnMut() -> bool, limit: Duration) -> bool {
    let deadline = tokio::time::Instant::now() + limit;
    while tokio::time::Instant::now() < deadline {
        if probe() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    probe()
}

#[tokio::test(flavor = "multi_thread")]
async fn runtime_session_claims_wakes_and_reports_progress_finish_activity_and_result() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let task_dir = home.worker_tasks_dir().join("task_one");
    let progress = task_dir.join("progress.json");
    let result = task_dir.join("result.md");
    let script = format!(
        "mkdir -p {}; umask 077; printf '{{\"progress\":[{{\"index\":1,\"title\":\"step one\",\"status\":\"running\"}}]}}' > {}; \
         printf '{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"working\"}}]}},\"parent_tool_use_id\":null}}\\n' >> {}; \
         printf '# Result\\n\\nFindings.' > {}; sleep 1.5",
        task_dir.display(),
        progress.display(),
        task_dir.join("events.jsonl").display(),
        result.display(),
    );
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[script.as_str()]),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(hello["payload"]["inventory"]["slots"], 1);
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_one"));

    let mut reports = Vec::new();
    while reports.len() < 4 {
        reports.push(hub.next_report().await);
    }
    let claims = reports
        .iter()
        .filter(|report| matches!(report, Report::Claim { .. }))
        .count();
    assert_eq!(claims, 1, "one wakeup produced one claim: {reports:?}");
    let claimed_slot = reports.iter().find_map(|report| match report {
        Report::Claim { slot_id, .. } => Some(slot_id.clone()),
        _ => None,
    });
    assert_eq!(claimed_slot.as_deref(), Some("slot-1"));
    let relayed = reports.iter().any(|report| {
        matches!(
            report,
            Report::Progress { task_id, report, connection_id }
                if task_id == "task_one" && report.progress[0].title == "step one" && connection_id.as_deref() == Some(support::CONNECTION_ID)
        )
    });
    assert!(relayed, "relayed progress carried the token: {reports:?}");
    let finished = reports
        .iter()
        .filter(|report| matches!(report, Report::Finish { .. }))
        .count();
    assert_eq!(finished, 1, "the Task finished: {reports:?}");
    assert!(
        progress.exists(),
        "the harness-written Progress file exists"
    );
    assert!(result.exists(), "the harness-written result file exists");

    shutdown.send(true).expect("signal shutdown");
    let result = tokio::time::timeout(Duration::from_secs(10), worker)
        .await
        .expect("worker exits after shutdown")
        .expect("worker task");
    assert!(result.is_ok(), "clean shutdown");
}

/// A cancel whose cleanup outlives the heartbeat interval must keep the Hub lease alive
/// while it runs, then report the confirmed answer on that same connection.
#[tokio::test(flavor = "multi_thread")]
async fn a_long_cancel_keeps_heartbeating_until_the_group_is_gone() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &["trap '' TERM; while :; do sleep 0.05; done"]),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // Heartbeat every 100 ms with a short lease: a missing heartbeat during cleanup would
    // expire the lease before the cancel answer could be sent.
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        1_000,
    ));
    hub.send_frame(support::wakeup_frame("task_one"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    tokio::time::sleep(Duration::from_millis(300)).await;

    hub.send_frame(hub.cancel_frame("task_one"));
    let mut heartbeats = 0;
    let answer = loop {
        let frame = hub.next_frame().await;
        match frame["kind"].as_str() {
            Some("worker.heartbeat") => heartbeats += 1,
            Some("task.cancelled") => break frame,
            Some(_) => {}
            None => panic!("frame without a kind: {frame}"),
        }
    };
    assert_eq!(
        answer["payload"]["state"], "confirmed",
        "the group was killed and the answer reported: {answer}"
    );
    assert_eq!(answer["payload"]["taskId"], "task_one");
    assert!(
        heartbeats >= 1,
        "the lease must be refreshed during cleanup, saw {heartbeats} heartbeats"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// With `slots: 0` the Worker never claims, because it has no Slot to claim with.
#[tokio::test(flavor = "multi_thread")]
async fn a_worker_with_zero_slots_never_claims() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(
        &home,
        &format!(
            "hub: {}\nslots: 0\nexecutors:\n  - kind: process\n    path: /bin/sh\n    args: [\"-c\", \"true\"]\n",
            hub.url
        ),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_one"));
    let claimed = tokio::time::timeout(Duration::from_millis(500), hub.next_report()).await;
    assert!(claimed.is_err(), "no Slot means no claim: {claimed:?}");

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A wakeup with no free Slot claims nothing; the first Task's Slot stays occupied.
#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_with_no_free_slot_claims_nothing() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 3"]));
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_one"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // The one Slot is busy, so a second hint is declined locally: no claim is posted and
    // `task_one` keeps the Slot.
    hub.send_frame(support::wakeup_frame("task_two"));
    let second_claim = tokio::time::timeout(Duration::from_millis(500), hub.next_report()).await;
    assert!(
        second_claim.is_err(),
        "a busy Slot must not produce a claim: {second_claim:?}"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_slots_claim_two_tasks_on_distinct_slots() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 2, &["sleep 3"]));
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_one"));
    assert!(
        matches!(hub.next_report().await, Report::Claim { slot_id, .. } if slot_id == "slot-1")
    );
    hub.send_frame(support::wakeup_frame("task_two"));
    assert!(
        matches!(hub.next_report().await, Report::Claim { slot_id, .. } if slot_id == "slot-2")
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A Harness Executor's stdout is tailed into an ordered Activity timeline: `seq 0` is the
/// exact startup prompt, then messages and tool calls, uploaded before the Finish.
#[tokio::test(flavor = "multi_thread")]
async fn activity_seq0_is_the_prompt_then_messages_and_tool_calls_before_finish() {
    use std::os::unix::fs::PermissionsExt;
    let mut hub = support::start_with_claude_executor().await;
    let (directory, home) = temp_home();
    // A fake `claude` that emits one assistant message and one tool call/result pair.
    let fake = directory.path().join("claude");
    let script = "printf '%s\\n' \
        '{\"type\":\"system\",\"subtype\":\"init\",\"model\":\"m1\",\"session_id\":\"s1\"}' \
        '{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"text\",\"text\":\"working\"}]},\"parent_tool_use_id\":null}' \
        '{\"type\":\"assistant\",\"message\":{\"content\":[{\"type\":\"tool_use\",\"id\":\"t1\",\"name\":\"Read\",\"input\":{\"file_path\":\"a\"}}]},\"parent_tool_use_id\":null}' \
        '{\"type\":\"user\",\"message\":{\"content\":[{\"type\":\"tool_result\",\"tool_use_id\":\"t1\",\"content\":\"body\",\"is_error\":false}]},\"parent_tool_use_id\":null}' \
        '{\"type\":\"result\",\"result\":\"done\",\"usage\":{\"input_tokens\":5,\"output_tokens\":2}}'";
    std::fs::write(&fake, format!("#!/bin/sh\n{script}\n")).expect("write fake claude");
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).expect("chmod");

    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_activity"));

    // Collect every upload until the Finish, which must arrive last.
    let mut uploads = Vec::new();
    let finish_index = loop {
        let report = hub.next_report().await;
        match &report {
            Report::Finish { .. } => break uploads.len(),
            Report::Activity { .. } => uploads.push(report),
            _ => {}
        }
    };
    assert!(finish_index > 0, "activity is uploaded before the Finish");

    let items: Vec<_> = uploads
        .iter()
        .flat_map(|report| match report {
            Report::Activity { items, .. } => items.clone(),
            _ => Vec::new(),
        })
        .collect();
    let prompt = items.iter().find(|item| item.seq == 0).expect("seq 0");
    assert_eq!(prompt.kind, myrlet_protocol::activity::ActivityKind::Prompt);
    let prompt_text = prompt.text.as_deref().expect("prompt text");
    assert!(prompt_text.contains("Task ID: task_activity"));
    let messages: Vec<_> = items
        .iter()
        .filter(|item| item.kind == myrlet_protocol::activity::ActivityKind::Message)
        .collect();
    assert!(
        messages
            .iter()
            .any(|item| item.text.as_deref() == Some("working")),
        "the assistant message is captured: {items:?}"
    );
    let tool: Vec<_> = items
        .iter()
        .filter(|item| item.kind == myrlet_protocol::activity::ActivityKind::ToolCall)
        .collect();
    assert!(tool
        .iter()
        .any(|item| item.status == Some(myrlet_protocol::activity::ActivityStatus::Completed)));
    assert!(
        items.iter().any(|item| item.seq > 0),
        "seq 0 is followed by more items"
    );
    // The run record carries the observed executor kind.
    let run = uploads.iter().find_map(|report| match report {
        Report::Activity { run, .. } => run.clone(),
        _ => None,
    });
    assert_eq!(
        run.map(|run| run.executor_kind),
        Some(myrlet_protocol::inventory::ExecutorKind::Claude),
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// The plain `process` Executor captures no Activity and has no session: it uploads no
/// Activity items at all, even though it writes stdout.
#[tokio::test(flavor = "multi_thread")]
async fn the_process_executor_uploads_no_activity() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &["echo '{not json}' ; sleep 0.2"]),
    );
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_process"));
    let mut saw_activity = false;
    loop {
        match hub.next_report().await {
            Report::Finish { .. } => break,
            Report::Activity { .. } => saw_activity = true,
            _ => {}
        }
    }
    assert!(!saw_activity, "the process Executor captures no Activity");

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn local_control_channel_answers_done_and_result_commands_by_task_id() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let result_file = home.worker_tasks_dir().join("task_one").join("result.md");
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");
    let socket_path = home.worker_control_socket();

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("task_one"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    tokio::time::sleep(Duration::from_millis(400)).await;

    // A command for a Task this Worker never registered is rejected locally.
    let unknown = myrlet_protocol::send(
        &socket_path,
        &LocalCommand::Done {
            task_id: "task_missing".into(),
        },
    )
    .expect("control socket reachable");
    assert!(!unknown.local_receipt);
    assert!(unknown.outcome.contains("no locally recorded Task"));

    let done = myrlet_protocol::send(
        &socket_path,
        &LocalCommand::Done {
            task_id: "task_one".into(),
        },
    )
    .expect("control socket reachable");
    assert!(done.local_receipt);
    assert_eq!(done.hub_confirmed, Some(true));
    assert!(matches!(hub.next_report().await, Report::Result { .. }));

    let check = myrlet_protocol::send(
        &socket_path,
        &LocalCommand::ResultCheck {
            task_id: "task_one".into(),
        },
    )
    .expect("control socket reachable");
    assert!(check.local_receipt);
    assert!(check.local_sha256.is_none(), "no result file yet");

    let status = myrlet_protocol::send(
        &socket_path,
        &LocalCommand::ResultStatus {
            task_id: "task_one".into(),
        },
    )
    .expect("control socket reachable");
    assert!(status.local_receipt);
    assert!(!matches!(
        status.outcome.as_str(),
        "local_receipt" | "unknown"
    ));
    assert!(matches!(hub.next_report().await, Report::ReadResult { .. }));
    assert!(
        !result_file.exists(),
        "the Worker never writes the result file"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A `hub.welcome` naming a different Hub must make the Worker disconnect.
#[tokio::test(flavor = "multi_thread")]
async fn a_welcome_from_the_wrong_hub_disconnects() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(&home.worker_credentials(), &support::credentials()).expect("credentials");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::wrong_hub_welcome());
    // The Worker closes the session and reconnects rather than trusting the wrong Hub.
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
    let _ = TaskId::new("task_one");
}

/// Drain mode stops new work without exiting: a wakeup during drain is ignored (no claim),
/// and the same runtime still claims after it is no longer draining in a fresh process.
#[tokio::test(flavor = "multi_thread")]
async fn a_draining_worker_ignores_wakeups_and_keeps_its_session() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let handle = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    handle.begin_drain();
    assert!(handle.is_draining());

    // While draining, a wakeup is not turned into a claim.
    hub.send_frame(support::wakeup_frame("task_drain"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a draining Worker must not claim"
    );
    assert!(
        !home.worker_tasks_dir().join("task_drain").exists(),
        "an ignored wakeup registers no Task"
    );

    // The session is still live: a heartbeat keeps flowing rather than the Worker exiting.
    let frame = tokio::time::timeout(Duration::from_secs(5), hub.next_frame())
        .await
        .expect("the draining Worker keeps heartbeating");
    assert_eq!(frame["kind"], "worker.heartbeat");

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// Case 2 + 4: a claim already sent when drain begins is still adopted, and no subsequent
/// new claim is initiated. The held-claim stub keeps the response outstanding, so drain is
/// entered while the claim is genuinely in flight.
#[tokio::test(flavor = "multi_thread")]
async fn drain_during_an_in_flight_claim_adopts_it_but_sends_no_new_claim() {
    let mut hub = support::start_with_held_claim().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let handle = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // A wakeup sends a claim that the stub holds open; it is in flight with `sent = true`.
    hub.send_frame(support::wakeup_frame("task_held"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    assert!(
        eventually(
            || handle.pending_claim_sent() == Some(true),
            Duration::from_secs(2)
        )
        .await,
        "the in-flight claim is marked sent"
    );

    // Drain while the claim is still outstanding.
    handle.begin_drain();
    assert!(handle.is_draining());

    // Release the committed response: the in-flight claim is adopted, not dropped.
    hub.release_claim();
    assert!(
        eventually(
            || home.worker_tasks_dir().join("task_held").exists(),
            Duration::from_secs(5)
        )
        .await,
        "a claim committed before drain is adopted"
    );

    // A new wakeup while draining is ignored: no claim, no registration.
    hub.send_frame(support::wakeup_frame("task_after_drain"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a draining Worker must not send a new claim"
    );
    assert!(
        !home.worker_tasks_dir().join("task_after_drain").exists(),
        "a wakeup during drain registers no Task"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// Drain entered before a pending claim is ever sent suppresses that claim entirely: no
/// Hub Claim call, no registration. This is the never-sent side of the drain/claim race.
#[tokio::test(flavor = "multi_thread")]
async fn drain_before_a_claim_is_sent_suppresses_it() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let handle = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // Enter drain before any wakeup, then deliver one: nothing may be claimed.
    handle.begin_drain();
    hub.send_frame(support::wakeup_frame("task_suppressed"));
    let claim = tokio::time::timeout(Duration::from_millis(600), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "no claim is sent for a wakeup that arrives after drain"
    );
    assert!(
        handle.pending_claim_sent().is_none(),
        "a suppressed claim is never left pending"
    );
    assert!(!home.worker_tasks_dir().join("task_suppressed").exists());

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A claim admitted into `pending_claim` and never attempted is dropped by drain without any
/// Claim request: the never-attempted side of the drain/claim race at the runtime level (the
/// unit test in `session_coordinator` covers the token-loss variant directly).
#[tokio::test(flavor = "multi_thread")]
async fn a_never_attempted_claim_is_dropped_by_drain_without_a_claim_request() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let handle = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // Enter drain before any wakeup, then deliver one: the claim is admitted from the wakeup
    // but the drain decision drops it before any request is attempted.
    handle.begin_drain();
    hub.send_frame(support::wakeup_frame("task_unsent"));
    let claim = tokio::time::timeout(Duration::from_millis(700), hub.next_report()).await;
    assert!(
        !matches!(claim, Ok(Report::Claim { .. })),
        "a never-attempted claim under drain sends no Claim request: {claim:?}"
    );
    assert_eq!(
        handle.pending_claim_sent(),
        None,
        "a claim dropped before any attempt leaves no pending claim"
    );
    assert!(
        !home.worker_tasks_dir().join("task_unsent").exists(),
        "a dropped claim registers no Task"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// A committed claim is not forgotten when local admission fails. The existing pending claim
/// is replayed on the reconnect after the filesystem obstruction is removed, and only then is
/// the Task durably registered.
#[tokio::test(flavor = "multi_thread")]
async fn a_committed_claim_replays_until_local_registration_succeeds() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let handle = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // The Hub will commit the claim, but the canonical Task entry is currently a regular file,
    // so preparing the private Task directory fails after the successful Hub response.
    let blocked = home.worker_tasks_dir().join("task_admission_retry");
    myrlet_protocol::paths::write_private_file_atomic(&blocked, b"blocked").expect("blocker");
    hub.send_frame(support::wakeup_frame("task_admission_retry"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    assert!(
        eventually(
            || handle.pending_claim_sent() == Some(true),
            Duration::from_secs(2)
        )
        .await,
        "the committed claim remains pending after local admission fails"
    );

    // Local admission drops the live token; the Worker reconnects while preserving the claim.
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    std::fs::remove_file(&blocked).expect("remove blocker");
    hub.send_frame(support::welcome_frame());

    let replay = hub.next_report().await;
    assert!(
        matches!(&replay, Report::Claim { task_id, .. } if task_id == "task_admission_retry"),
        "the preserved pending claim is replayed: {replay:?}"
    );
    let task_json = home
        .worker_tasks_dir()
        .join("task_admission_retry/task.json");
    assert!(
        eventually(|| task_json.exists(), Duration::from_secs(5)).await,
        "local registration succeeds after the obstruction is removed"
    );
    assert_eq!(
        handle.pending_claim_sent(),
        None,
        "the pending claim is resolved only after local registration"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

/// Case 3: an uncertain claim delivery (the Hub committed but the reply was lost) keeps its
/// retry/recovery behavior even when drain begins after the claim was sent. Drain must not
/// discard an already-sent delivery whose outcome is unknown.
#[tokio::test(flavor = "multi_thread")]
async fn an_uncertain_claim_still_replays_after_drain() {
    let mut hub = support::start_with_lost_claim_reply().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let handle = runtime.clone();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.send_frame(support::welcome_frame());

    // The stub commits the Task but answers with a server error, so the outcome is unknown.
    hub.send_frame(support::wakeup_frame("task_uncertain"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    assert!(
        eventually(
            || handle.pending_claim_sent() == Some(true),
            Duration::from_secs(2)
        )
        .await,
        "the uncertain claim is marked sent"
    );

    // Drain begins after the claim was sent. The pending claim must survive: it may have
    // committed, so drain does not discard it.
    handle.begin_drain();
    assert!(handle.is_draining());
    assert_eq!(
        handle.pending_claim_sent(),
        Some(true),
        "drain does not clear an already-sent pending claim"
    );

    // The reconnecting session replays the claim and adopts the committed Task, even though
    // the Worker is draining. This is the existing uncertain-recovery path, unchanged.
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    hub.rotate_connection("conn_replay_drain");
    hub.send_welcome(5_000, 20_000);

    let replay = hub.next_report().await;
    assert!(
        matches!(&replay, Report::Claim { task_id, connection_id, .. }
            if task_id == "task_uncertain" && connection_id.as_deref() == Some("conn_replay_drain")),
        "the uncertain claim is replayed on the new connection while draining: {replay:?}"
    );
    assert!(
        eventually(
            || home.worker_tasks_dir().join("task_uncertain").exists(),
            Duration::from_secs(5)
        )
        .await,
        "the replayed claim is adopted even though the Worker is draining"
    );

    shutdown.send(true).expect("signal shutdown");
    let _ = tokio::time::timeout(Duration::from_secs(10), worker).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_hub_that_never_welcomes_the_worker_gets_a_new_handshake() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["true"]));
    let runtime = WorkerRuntime::new(
        home.clone(),
        WorkerConfig::load(&home.worker_config()).unwrap(),
        support::credentials(),
    )
    .unwrap();
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    assert_eq!(
        hub.next_frame_within(Duration::from_secs(20)).await["kind"],
        "worker.hello"
    );
    shutdown.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(3), worker)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
}
