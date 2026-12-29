//! Worker reconnect and reconciliation behavior across Hub restarts, a stale claim conflict,
//! and exact replay of an acknowledged lifecycle report whose reply was lost.
#![cfg(unix)]

use crate::support;

use std::time::Duration;

use protocol::{ensure_private_dir, write_private_file_atomic, LifecycleEvent, SlotId};
use support::{eventually, Report};

async fn next_lifecycle(hub: &mut support::StubHub) -> support::LifecycleAttempt {
    tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            if let Report::Lifecycle {
                task_id,
                connection_id,
                seq,
                observed_at_ms,
                event,
            } = hub.next_report().await
            {
                return support::LifecycleAttempt {
                    task_id,
                    connection_id,
                    seq,
                    observed_at_ms,
                    event,
                };
            }
        }
    })
    .await
    .expect("the Worker reported a lifecycle transition")
}

#[tokio::test(flavor = "multi_thread")]
async fn worker_reconnects_after_hub_restart_and_resumes_reconciliation() {
    const TASK: &str = "M7Q3W9E2R5T8Y4K6";
    let mut hub = support::start().await;
    let run = support::boot(&hub, &support::process_yaml(&hub.url, 1, &["sleep 30"]));
    let home = run.home.clone();

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));
    let begin = next_lifecycle(&mut hub).await;
    assert_eq!(begin.task_id, TASK);
    assert_eq!(begin.seq, 1);
    assert!(matches!(
        begin.event,
        LifecycleEvent::Begin {
            round_number: 1,
            ..
        }
    ));
    assert_eq!(begin.connection_id.as_deref(), Some(support::CONNECTION_ID));

    let record = support::stored_record(&home, TASK).expect("registered Task");
    let execution_ref = record.execution_ref.clone().expect("process identity");
    let identity =
        execution::ProcessIdentity::parse(execution_ref.as_str()).expect("parse execution ref");
    assert_eq!(
        execution::probe_identity(&identity),
        execution::Probe::Alive
    );

    hub.restart("conn_after_restart").await;
    hub.complete_restart_handshake().await;

    let progress = home
        .worker_tasks_dir()
        .join(TASK)
        .join("rounds/1/progress.json");
    ensure_private_dir(progress.parent().unwrap()).expect("round directory");
    write_private_file_atomic(
        &progress,
        br#"{"progress":[{"index":1,"title":"reconciled after restart","status":"done","estimateMin":1}]}"#,
    )
    .expect("write Progress");

    let report = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            match hub.next_report().await {
                Report::Progress {
                    task_id,
                    connection_id,
                    report,
                } => break (task_id, connection_id, report),
                Report::Claim { .. } => {
                    panic!("the restarted Hub must not reclaim or relaunch the registered Task")
                }
                _ => {}
            }
        }
    })
    .await
    .expect("the reconnected Worker reconciled Progress");

    assert_eq!(report.0, TASK);
    assert_eq!(report.1.as_deref(), Some("conn_after_restart"));
    assert_eq!(report.2.progress[0].title, "reconciled after restart");
    assert_eq!(
        execution::probe_identity(&identity),
        execution::Probe::Alive
    );
    assert_eq!(support::occupied_slots(&home), vec![SlotId::new("slot-1")]);

    run.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_stale_claim_conflict_does_not_disrupt_an_unrelated_active_slot() {
    const ACTIVE: &str = "N8R4X2C6V9B3M7K5";
    const STALE: &str = "P5T2Y7H4D8J3W6Q9";
    let mut hub = support::start().await;
    let (_directory, home) = support::temp_home();
    support::write_config(&home, &support::process_yaml(&hub.url, 2, &["sleep 30"]));
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(ACTIVE));
    assert!(matches!(
        hub.next_report().await,
        Report::Claim { task_id, slot_id, .. }
            if task_id == ACTIVE && slot_id == "slot-1"
    ));
    assert_eq!(next_lifecycle(&mut hub).await.task_id, ACTIVE);

    let active = support::stored_record(&home, ACTIVE).expect("active Task record");
    let execution_ref = active.execution_ref.clone().expect("active execution");
    let identity =
        execution::ProcessIdentity::parse(execution_ref.as_str()).expect("parse execution ref");
    assert_eq!(
        execution::probe_identity(&identity),
        execution::Probe::Alive
    );

    hub.refuse_claim(STALE);
    hub.send_frame(support::wakeup_frame(STALE));
    assert!(matches!(
        hub.next_report().await,
        Report::Claim { task_id, slot_id, .. }
            if task_id == STALE && slot_id == "slot-2"
    ));

    assert!(
        tokio::time::timeout(Duration::from_millis(750), hub.next_report())
            .await
            .is_err(),
        "a definite 409 claim refusal must not retry"
    );
    assert!(
        support::stored_record(&home, STALE).is_none(),
        "the refused Task was not admitted locally"
    );
    assert_eq!(
        support::occupied_slots(&home),
        vec![SlotId::new("slot-1")],
        "only the unrelated active Task still occupies a Slot"
    );
    assert_eq!(
        execution::probe_identity(&identity),
        execution::Probe::Alive,
        "the 409 claim refusal did not terminate the unrelated active execution"
    );

    support::stop_worker(worker, shutdown).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn an_exact_lifecycle_replay_is_acknowledged_without_advancing_twice() {
    const TASK: &str = "Q6W8E3R7T2Y9F5H4";
    let mut hub = support::start_with_lost_first_lifecycle_reply().await;
    let (directory, home) = support::temp_home();
    let stop = directory.path().join("stop-process");
    let script = format!("while [ ! -f '{}' ]; do sleep 0.05; done", stop.display());
    support::write_config(
        &home,
        &support::process_yaml(&hub.url, 1, &[script.as_str()]),
    );
    let (worker, shutdown) = support::spawn_configured(&home);

    hub.complete_handshake().await;
    hub.send_frame(support::wakeup_frame(TASK));
    assert!(matches!(hub.next_report().await, Report::Claim { .. }));

    let first = next_lifecycle(&mut hub).await;
    assert_eq!(first.task_id, TASK);
    assert_eq!(first.seq, 1);
    assert!(matches!(
        first.event,
        LifecycleEvent::Begin {
            round_number: 1,
            ..
        }
    ));

    let replay = next_lifecycle(&mut hub).await;
    assert_eq!(replay, first, "the lost acknowledgement replays exactly");

    assert!(
        eventually(
            || support::stored_record(&home, TASK)
                .is_some_and(|record| record.lifecycle.head().is_none()),
            Duration::from_secs(5)
        )
        .await,
        "the duplicate receipt advances the lifecycle queue exactly once"
    );

    std::fs::write(stop, b"stop").expect("stop process");
    let settle = next_lifecycle(&mut hub).await;
    let finish = next_lifecycle(&mut hub).await;
    assert_eq!(settle.task_id, TASK);
    assert_eq!(settle.seq, 2);
    assert!(matches!(
        settle.event,
        LifecycleEvent::Settle {
            round_number: 1,
            ..
        }
    ));
    assert_eq!(finish.task_id, TASK);
    assert_eq!(finish.seq, 3);
    assert!(matches!(finish.event, LifecycleEvent::Finish));

    support::stop_worker(worker, shutdown).await;
}
