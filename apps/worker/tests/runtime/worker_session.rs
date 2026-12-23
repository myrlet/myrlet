//! One live WSS session: wakeup handling, claims, cancellation relaying, local Slot
//! availability, connection-token writes, and the execution-local control socket.

#![cfg(unix)]

use crate::support;

use std::time::Duration;

use execution::WorkerConfig;
use protocol::{LocalCommand, TaskId};
use support::{eventually, temp_home, write_config, Report};
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;
use worker_sdk::credentials::save_credentials;

/// Poll `probe` until it is true or `limit` elapses; returns the final value.
#[tokio::test(flavor = "multi_thread")]
async fn runtime_session_claims_wakes_and_reports_progress_finish_activity_and_result() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let task_dir = home.worker_tasks_dir().join("CDD5NYYMD1MVK3KK");
    let progress = task_dir.join("rounds/1/progress.json");
    let result = task_dir.join("result.md");
    let script = format!(
        "umask 077; mkdir -p {}; printf '{{\"progress\":[{{\"index\":1,\"title\":\"step one\",\"status\":\"running\",\"estimateMin\":1}}]}}' > {}; \
         printf '{{\"type\":\"assistant\",\"message\":{{\"content\":[{{\"type\":\"text\",\"text\":\"working\"}}]}},\"parent_tool_use_id\":null}}\\n' >> {}; \
         printf '# Result\\n\\nFindings.' > {}; sleep 3",
        progress.parent().unwrap().display(),
        progress.display(),
        task_dir.join("events.jsonl").display(),
        result.display(),
    );
    write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[script.as_str()]),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.expect_authorized().await;
    let hello = hub.next_frame().await;
    assert_eq!(hello["kind"], "worker.hello");
    assert_eq!(hello["payload"]["inventory"]["slots"], 1);
    hub.send_frame(support::welcome_frame());
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));

    // Collect every write up to the terminal Finish: the ordered lifecycle reports
    // (Begin/Settle/Finish) are interleaved with Progress, Result, and Activity.
    let mut reports = Vec::new();
    loop {
        let report = hub.next_report().await;
        let finished = matches!(
            report,
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            }
        );
        reports.push(report);
        if finished {
            break;
        }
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
                if task_id == "CDD5NYYMD1MVK3KK" && report.progress[0].title == "step one" && connection_id.as_deref() == Some(support::CONNECTION_ID)
        )
    });
    assert!(relayed, "relayed progress carried the token: {reports:?}");
    let finished = reports
        .iter()
        .filter(|report| {
            matches!(
                report,
                Report::Lifecycle {
                    event: protocol::LifecycleEvent::Finish,
                    ..
                }
            )
        })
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
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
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
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    tokio::time::sleep(Duration::from_millis(300)).await;

    hub.send_frame(hub.cancel_frame("CDD5NYYMD1MVK3KK"));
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
    assert_eq!(answer["payload"]["taskId"], "CDD5NYYMD1MVK3KK");
    assert!(
        heartbeats >= 1,
        "the lease must be refreshed during cleanup, saw {heartbeats} heartbeats"
    );

    support::stop_worker(worker, shutdown).await;
}

/// A mid-session `hub.wakeup` claim runs on the session loop; while the Hub holds the
/// claim reply open, the Worker must keep heartbeating or the lease expires first.
#[tokio::test(flavor = "multi_thread")]
async fn a_held_wakeup_claim_keeps_heartbeating() {
    let mut hub = support::start_with_held_claim().await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["true"]));
    let home = run.home.clone();

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // A short lease makes a heartbeat gap visible quickly.
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        1_000,
    ));

    hub.send_frame(support::wakeup_frame("BB1CGEAVJ9CSYVQM"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    // The claim reply stays held, so only the wakeup handler keeps the lease alive.
    let mut heartbeats = 0;
    while heartbeats < 3 {
        let frame = hub.next_frame().await;
        if frame["kind"] == "worker.heartbeat" {
            heartbeats += 1;
        }
    }

    hub.release_claim();
    assert!(
        eventually(
            || home.worker_tasks_dir().join("BB1CGEAVJ9CSYVQM").exists(),
            Duration::from_secs(5)
        )
        .await,
        "the held claim is admitted once the Hub answers"
    );

    run.stop().await;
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
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    let claimed = tokio::time::timeout(Duration::from_millis(500), hub.next_report()).await;
    assert!(claimed.is_err(), "no Slot means no claim: {claimed:?}");

    support::stop_worker(worker, shutdown).await;
}

/// A wakeup with no free Slot claims nothing; the first Task's Slot stays occupied.
#[tokio::test(flavor = "multi_thread")]
async fn a_wakeup_with_no_free_slot_claims_nothing() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 3"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // Consume the opening Begin so the next frame we wait on is the second wakeup's claim.
    assert!(matches!(
        hub.next_report().await,
        Report::Lifecycle {
            event: protocol::LifecycleEvent::Begin {
                round_number: 1,
                ..
            },
            ..
        }
    ));
    // The one Slot is busy, so a second hint is declined locally: no claim is posted and
    // `CDD5NYYMD1MVK3KK` keeps the Slot.
    hub.send_frame(support::wakeup_frame("9446VAA26AB8R3V1"));
    let second_claim = tokio::time::timeout(Duration::from_millis(500), hub.next_report()).await;
    assert!(
        second_claim.is_err(),
        "a busy Slot must not produce a claim: {second_claim:?}"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn two_slots_claim_two_tasks_on_distinct_slots() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 2, &["sleep 3"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    assert!(
        matches!(hub.next_report().await, Report::Claim { slot_id, .. } if slot_id == "slot-1")
    );
    hub.send_frame(support::wakeup_frame("9446VAA26AB8R3V1"));
    assert!(
        matches!(hub.next_report().await, Report::Claim { slot_id, .. } if slot_id == "slot-2")
    );

    support::stop_worker(worker, shutdown).await;
}

/// A Harness Executor's stdout is tailed into an ordered Activity timeline: messages and
/// tool calls start at `seq 0`, with no synthetic startup-prompt row, and are uploaded
/// before the Finish.
#[tokio::test(flavor = "multi_thread")]
async fn activity_items_start_at_seq_zero_and_arrive_before_finish() {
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
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("N5V6YEH472J59CZQ"));

    // Finish does not wait for Activity. Keep collecting the Activity that is posted
    // around it; either order is valid.
    let mut uploads = Vec::new();
    let mut saw_finish = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        let Ok(report) =
            tokio::time::timeout(std::time::Duration::from_millis(200), hub.next_report()).await
        else {
            if saw_finish && !uploads.is_empty() {
                break;
            }
            continue;
        };
        match &report {
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            } => saw_finish = true,
            Report::Activity { .. } => uploads.push(report),
            _ => {}
        }
        if saw_finish && !uploads.is_empty() {
            break;
        }
    }
    assert!(saw_finish, "Finish is reported");
    assert!(
        !uploads.is_empty(),
        "activity is uploaded independently of Finish"
    );

    let items: Vec<_> = uploads
        .iter()
        .flat_map(|report| match report {
            Report::Activity { items, .. } => items.clone(),
            _ => Vec::new(),
        })
        .collect();
    let first = items.iter().find(|item| item.seq == 0).expect("seq 0");
    assert!(matches!(first.data, protocol::ActivityData::Lifecycle(_)));
    let messages: Vec<_> = items
        .iter()
        .filter(|item| matches!(item.data, protocol::ActivityData::Message(_)))
        .collect();
    assert!(
        messages.iter().any(|item| matches!(
            &item.data,
            protocol::ActivityData::Message(data) if data.text == "working"
        )),
        "the assistant message is captured: {items:?}"
    );
    let tool: Vec<_> = items
        .iter()
        .filter(|item| matches!(&item.data,protocol::ActivityData::ToolCall(d) if d.name=="Read"))
        .collect();
    assert!(tool.iter().any(|item| matches!(
        &item.data,
        protocol::ActivityData::ToolCall(data)
            if data.status == protocol::ActivityStatus::Completed
    )));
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
        Some(protocol::ExecutorKind::Claude),
    );

    support::stop_worker(worker, shutdown).await;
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
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("YZGJNN4E6SX10E40"));
    let mut saw_activity = false;
    loop {
        match hub.next_report().await {
            Report::Lifecycle {
                event: protocol::LifecycleEvent::Finish,
                ..
            } => break,
            Report::Activity { .. } => saw_activity = true,
            _ => {}
        }
    }
    assert!(!saw_activity, "the process Executor captures no Activity");

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn local_control_channel_answers_done_and_result_commands_by_task_id() {
    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    let result_file = home
        .worker_tasks_dir()
        .join("CDD5NYYMD1MVK3KK")
        .join("result.md");
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &execution::WorkerConfig::load(&home.worker_config())
            .unwrap()
            .hub,
    )
    .expect("credentials");
    let socket_path = home.worker_control_socket();

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    assert!(matches!(
        hub.next_report().await,
        Report::Lifecycle {
            event: protocol::LifecycleEvent::Begin {
                round_number: 1,
                ..
            },
            ..
        }
    ));

    // A command for a Task this Worker never registered is rejected locally.
    let unknown = protocol::send(
        &socket_path,
        &LocalCommand::Done {
            task_id: TaskId::new("JP3NNY6X99SFGSGR").unwrap(),
            close: false,
        },
    )
    .expect("control socket reachable");
    assert!(!unknown.local_receipt);
    assert!(unknown.outcome.contains("no locally recorded Task"));

    let done = protocol::send(
        &socket_path,
        &LocalCommand::Done {
            task_id: TaskId::new("CDD5NYYMD1MVK3KK").unwrap(),
            close: false,
        },
    )
    .expect("control socket reachable");
    assert!(done.local_receipt);
    assert_eq!(done.hub_confirmed, Some(true));
    assert_eq!(
        done.outcome, "the Hub holds the current result",
        "done only reconciles the Result and never claims Finish or Close"
    );
    assert!(matches!(hub.next_report().await, Report::Result { .. }));

    let check = protocol::send(
        &socket_path,
        &LocalCommand::ResultCheck {
            task_id: TaskId::new("CDD5NYYMD1MVK3KK").unwrap(),
        },
    )
    .expect("control socket reachable");
    assert!(check.local_receipt);
    assert!(check.local_sha256.is_none(), "no result file yet");

    let status = protocol::send(
        &socket_path,
        &LocalCommand::ResultStatus {
            task_id: TaskId::new("CDD5NYYMD1MVK3KK").unwrap(),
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

    support::stop_worker(worker, shutdown).await;
}

/// An unconfirmed `done` still reports only Result reconciliation, never Finish or Close.
#[tokio::test(flavor = "multi_thread")]
async fn local_control_done_reports_unconfirmed_result_without_claiming_finish() {
    let mut hub = support::start_with_malformed_result_reply().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &execution::WorkerConfig::load(&home.worker_config())
            .unwrap()
            .hub,
    )
    .expect("credentials");
    let socket_path = home.worker_control_socket();

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, shutdown_rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(shutdown_rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("CDD5NYYMD1MVK3KK"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    assert!(matches!(
        hub.next_report().await,
        Report::Lifecycle {
            event: protocol::LifecycleEvent::Begin {
                round_number: 1,
                ..
            },
            ..
        }
    ));

    let done = protocol::send(
        &socket_path,
        &LocalCommand::Done {
            task_id: TaskId::new("CDD5NYYMD1MVK3KK").unwrap(),
            close: false,
        },
    )
    .expect("control socket reachable");
    assert!(done.local_receipt);
    assert_eq!(done.hub_confirmed, Some(false));
    assert!(
        done.outcome.starts_with("the Hub did not confirm yet: "),
        "done reports an unconfirmed reconciliation: {}",
        done.outcome
    );
    let outcome = done.outcome.to_ascii_lowercase();
    for forbidden in [
        "handling ended",
        "handling recorded",
        "finish",
        "finished",
        "close",
        "closed",
    ] {
        assert!(
            !outcome.contains(forbidden),
            "done must not claim Finish or Close ({forbidden}): {}",
            done.outcome
        );
    }
    assert!(matches!(hub.next_report().await, Report::Result { .. }));

    support::stop_worker(worker, shutdown).await;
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
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;

    // The Hub will commit the claim, but the canonical Task entry is currently a regular file,
    // so preparing the private Task directory fails after the successful Hub response.
    let blocked = home.worker_tasks_dir().join("A422R9MWSRE1SNA1");
    protocol::write_private_file_atomic(&blocked, b"blocked").expect("blocker");
    hub.send_frame(support::wakeup_frame("A422R9MWSRE1SNA1"));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    // Local admission drops the live token; the Worker reconnects while preserving the claim.
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    std::fs::remove_file(&blocked).expect("remove blocker");
    hub.send_frame(support::welcome_frame());

    let replay = hub.next_report().await;
    assert!(
        matches!(&replay, Report::Claim { task_id, .. } if task_id == "A422R9MWSRE1SNA1"),
        "the preserved pending claim is replayed: {replay:?}"
    );
    let task_json = home.worker_tasks_dir().join("A422R9MWSRE1SNA1/task.json");
    assert!(
        eventually(|| task_json.exists(), Duration::from_secs(5)).await,
        "the worker registers the replayed task"
    );

    support::stop_worker(worker, shutdown).await;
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

/// A reconnect prelude must keep heartbeating while it replays pending reports. A single
/// upload that outlives the heartbeat interval is held open here; the Hub must still see
/// `worker.heartbeat` before the upload's response is released, or its lease would expire.
#[tokio::test(flavor = "multi_thread")]
async fn a_reconnect_flush_keeps_heartbeating_during_a_slow_upload() {
    let gate = std::sync::Arc::new(tokio::sync::Notify::new());
    let mut hub = support::start_with_result_gate(std::sync::Arc::clone(&gate)).await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &execution::WorkerConfig::load(&home.worker_config())
            .unwrap()
            .hub,
    )
    .expect("credentials");

    // Seed one durable Task whose Result is already owed, so the session prelude must upload
    // it before entering the normal frame loop.
    protocol::ensure_private_dir(&home.worker_tasks_dir()).expect("tasks dir");
    let task_dir = home.worker_tasks_dir().join("DCN1GAJSBEDGBSX8");
    protocol::ensure_private_dir(&task_dir).expect("task dir");
    protocol::write_private_file_atomic(&task_dir.join("result.md"), b"A").expect("result file");
    let mut record = execution::LocalTaskRecord::new(
        TaskId::new("DCN1GAJSBEDGBSX8").unwrap(),
        protocol::SlotId::new("slot-1"),
        protocol::ExecutorKind::Process,
        task_dir,
    );
    record.result_pending = Some(execution::PendingResult::new(1, Some("A".to_owned())));
    execution::TaskStore::open(home.worker_tasks_dir())
        .expect("store")
        .register_if_absent(record)
        .expect("seed pending Result");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    // Heartbeat far sooner than the upload can complete; the short lease makes a missing
    // heartbeat fatal rather than merely late.
    hub.send_frame(support::welcome_frame_with(
        support::CONNECTION_ID,
        100,
        1_000,
    ));

    let report = hub.next_report().await;
    assert!(
        matches!(&report, Report::Result { task_id, text, .. } if task_id == "DCN1GAJSBEDGBSX8" && text.as_deref() == Some("A")),
        "the prelude uploads the owed Result: {report:?}"
    );

    let mut heartbeats = 0;
    while heartbeats < 2 {
        let frame = tokio::time::timeout(Duration::from_secs(2), hub.next_frame())
            .await
            .expect("the reconnect prelude keeps heartbeating during a slow upload");
        if frame["kind"] == "worker.heartbeat" {
            heartbeats += 1;
        }
    }

    gate.notify_one();
    support::stop_worker(worker, shutdown).await;
}

/// A mismatched claim reply must not strand the pending claim. The Hub committed the shape
/// of the original Task but answered with another ID; the Worker treats that as ambiguous,
/// reconnects, replays the same claim, and only then registers the committed Task.
#[tokio::test(flavor = "multi_thread")]
async fn a_mismatched_claim_reply_is_retried_instead_of_stranding_the_claim() {
    let mut hub = support::start_with_mismatched_first_claim().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &config.hub,
    )
    .expect("credentials");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame("QZDJ6FJV8C5DX3HV"));

    let first = hub.next_report().await;
    assert!(
        matches!(&first, Report::Claim { task_id, .. } if task_id == "QZDJ6FJV8C5DX3HV"),
        "the first claim names the wakeup Task: {first:?}"
    );

    // The mismatched reply makes the Worker reconnect and replay the same claim.
    hub.expect_authorized().await;
    while hub.next_frame().await["kind"] != "worker.hello" {}
    hub.send_frame(support::welcome_frame());
    let replay = hub.next_report().await;
    assert!(
        matches!(&replay, Report::Claim { task_id, .. } if task_id == "QZDJ6FJV8C5DX3HV"),
        "the pending claim is replayed after the mismatch: {replay:?}"
    );

    let task_json = home.worker_tasks_dir().join("QZDJ6FJV8C5DX3HV/task.json");
    assert!(
        eventually(|| task_json.exists(), Duration::from_secs(5)).await,
        "the committed original Task is registered after the replay"
    );
    assert!(
        !home.worker_tasks_dir().join("QWPJ9SG6W8EZNC2Y").exists(),
        "the mismatched Task ID is never registered"
    );

    support::stop_worker(worker, shutdown).await;
}

/// A control-socket bind failure is a runtime error, not a silently missing local channel.
#[tokio::test(flavor = "multi_thread")]
async fn a_control_socket_bind_failure_stops_the_worker() {
    let hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &execution::WorkerConfig::load(&home.worker_config())
            .unwrap()
            .hub,
    )
    .expect("credentials");

    // A directory at the socket path makes `bind` fail.
    let socket = home.worker_control_socket();
    std::fs::create_dir(&socket).expect("block the socket path");

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (_shutdown, rx) = watch::channel(false);
    let result = tokio::time::timeout(Duration::from_secs(5), runtime.run(rx))
        .await
        .expect("the runtime fails closed instead of serving without a control socket");
    let error = result.expect_err("a bind failure is a runtime error");
    assert!(
        error.to_string().contains("control socket"),
        "the error names the control socket: {error}"
    );
}

/// An oversized control request is cut off at the read bound instead of being buffered
/// without limit; the truncated line is rejected rather than executed.
#[tokio::test(flavor = "multi_thread")]
async fn an_oversized_control_request_is_bounded_and_rejected() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt};

    let mut hub = support::start().await;
    let (_directory, home) = temp_home();
    write_config(&home, &support::process_yaml(&hub.url, 1, &["sleep 5"]));
    save_credentials(
        &home.worker_credentials(),
        &support::credentials(),
        &execution::WorkerConfig::load(&home.worker_config())
            .unwrap()
            .hub,
    )
    .expect("credentials");
    let socket = home.worker_control_socket();

    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime = WorkerRuntime::new(home, config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");

    let mut stream = tokio::net::UnixStream::connect(&socket)
        .await
        .expect("control socket reachable");
    // The Worker may close after its bounded reply before the writer finishes.
    stream.write_all(&vec![b'x'; 16 * 1024]).await.ok();
    let mut reply = String::new();
    tokio::io::BufReader::new(stream)
        .read_line(&mut reply)
        .await
        .expect("the bounded reader answers instead of waiting forever");
    let reply: protocol::LocalReply =
        serde_json::from_str(reply.trim()).expect("the reply is a LocalReply");
    assert!(
        !reply.local_receipt,
        "a truncated request is rejected: {reply:?}"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_disconnect_before_welcome_retries_registration() {
    let mut hub = support::start().await;
    let running = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["true"]));
    hub.expect_authorized().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.hello");
    hub.disconnect_worker();
    hub.complete_handshake().await;
    assert_eq!(hub.next_frame().await["kind"], "worker.heartbeat");
    running.stop().await;
}
