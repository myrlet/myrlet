//! A settled Harness Round reports completed tool-call duration, count and errors; the
//! duration is clamped to the Round duration even when concurrent tool calls overlap.

#![cfg(unix)]

use crate::support;

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use execution::WorkerConfig;
use protocol::{ExecutorKind, LifecycleEvent};
use support::{temp_home, write_config, Report};
use tokio::sync::watch;
use worker::runtime::WorkerRuntime;

const TASK: &str = "GTAWJR6J12RSW289";

fn write_tool_claude(path: &Path) {
    std::fs::write(
        path,
        r#"#!/bin/sh
printf '%s\n' '{"type":"system","subtype":"init","model":"m","session_id":"sess-tools"}'
printf '%s\n' '{"type":"assistant","timestamp":"2026-12-19T12:00:00Z","message":{"content":[{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"a"}},{"type":"tool_use","id":"t2","name":"Bash","input":{"command":"b"}}]},"parent_tool_use_id":null,"uuid":"u1"}'
sleep 0.05
printf '%s\n' '{"type":"user","timestamp":"2026-12-19T12:00:01Z","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false,"content":"ok"},{"type":"tool_result","tool_use_id":"t2","is_error":true,"content":"bad"}]},"parent_tool_use_id":null,"uuid":"u2"}'
printf '%s\n' '{"type":"assistant","message":{"content":[{"type":"text","text":"DONE"}]},"parent_tool_use_id":null,"uuid":"u3"}'
printf '%s\n' '{"type":"result","subtype":"success","is_error":false,"result":"DONE"}'
cat > stdin.log
"#,
    )
    .expect("write fake claude");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("chmod");
}

#[tokio::test(flavor = "multi_thread")]
async fn settled_round_reports_clamped_tool_metrics() {
    let mut hub =
        support::start_with_claim_fixture(ExecutorKind::Claude, support::ClaimFixture::default())
            .await;
    let (directory, home) = temp_home();
    let fake = directory.path().join("claude");
    write_tool_claude(&fake);
    write_config(
        &home,
        &support::claude_yaml(&hub.url, 1, &fake.display().to_string()),
    );
    let config = WorkerConfig::load(&home.worker_config()).expect("config");
    let runtime =
        WorkerRuntime::new(home.clone(), config, support::credentials()).expect("runtime");
    let (shutdown, rx) = watch::channel(false);
    let worker = tokio::spawn(async move { runtime.run(rx).await });

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));

    let mut begin = None;
    let mut settle = None;
    let mut round_metrics = None;
    let mut finished = false;
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(20);
    while !(finished && round_metrics.is_some()) {
        let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
        let report = tokio::time::timeout(remaining, hub.next_report())
            .await
            .expect("the Worker reports the Round and finishes");
        match report {
            Report::Lifecycle {
                task_id,
                event:
                    LifecycleEvent::Begin {
                        round_number: 1, ..
                    },
                observed_at_ms,
                ..
            } if task_id == TASK => begin = Some(observed_at_ms),
            Report::Lifecycle {
                task_id,
                event:
                    LifecycleEvent::Settle {
                        round_number: 1, ..
                    },
                observed_at_ms,
                ..
            } if task_id == TASK => settle = Some(observed_at_ms),
            Report::Lifecycle {
                task_id,
                event: LifecycleEvent::Finish,
                ..
            } if task_id == TASK => finished = true,
            Report::RoundResult {
                task_id,
                tool_duration_ms,
                tool_call_count,
                tool_error_count,
                ..
            } if task_id == TASK && tool_call_count.is_some() => {
                round_metrics = Some((tool_duration_ms, tool_call_count, tool_error_count));
            }
            _ => {}
        }
    }

    let round_duration = settle.expect("Round settled") - begin.expect("Round began");
    let round_duration = u64::try_from(round_duration).expect("nonnegative Round duration");
    assert!(
        round_duration < 2_000,
        "the test Round is shorter than the 2x1000ms native tool durations: {round_duration}"
    );
    assert_eq!(
        round_metrics,
        Some((Some(round_duration), Some(2), Some(1))),
        "concurrent tool durations clamp to the Round duration"
    );

    support::stop_worker(worker, shutdown).await;
}
